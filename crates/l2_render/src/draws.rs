//! Groups what is drawn into as few commands as possible.
//!
//! First, the draws of all passes are collected in one list. Those in a row that need the
//! same pipeline, buffers and textures become a run, which takes a single command: the GPU
//! then reads the list by itself. Devices that cannot do that get one command for each draw.

use std::ops::Range;

use wgpu::{RenderPass, util::DrawIndexedIndirectArgs};

/// How something is drawn. Only says what makes a difference, so that more can be drawn
/// together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Shadow {
        cutout: bool,
    },
    DarkShadow,
    SunTint,
    Depth {
        cutout: bool,
        mirrored: bool,
        double_sided: bool,
    },
    Color {
        mirrored: bool,
        double_sided: bool,
    },
}

impl Look {
    /// What the shader looks at.
    pub fn needs(self) -> Needs {
        match self {
            Self::Shadow { cutout: false } | Self::Depth { cutout: false, .. } => Needs::Shape,
            Self::Color { .. } => Needs::Everything,
            _ => Needs::Holes,
        }
    }
}

/// Which parts of materials something needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Needs {
    /// None. What has no holes only needs its shape to have a shadow.
    Shape,
    /// What can be seen through: the base color of materials with a cutoff, and everything
    /// about glass.
    Holes,
    Everything,
}

/// The buffers with the vertices and indices of a mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MeshSource {
    /// Of the [buffers](crate::mesh_buffers::MeshBuffers).
    pub page: u32,
    /// Whether the vertices follow bones, and are in a buffer of their own.
    pub moved: bool,
}

/// What has to be the same for things that are drawn by one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawState {
    pub look: Look,
    pub source: MeshSource,
    /// Of the [materials](crate::materials::Materials::group).
    pub materials: u32,
}

/// Draws in a row with the same state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Run {
    pub state: DrawState,
    /// Indices into the list.
    draws: Range<u32>,
}

/// The runs of a pass.
pub(crate) type Runs = Range<usize>;

/// Everything that is drawn in a frame, except for what has to be drawn one by one.
#[derive(Default)]
pub(crate) struct Draws {
    list: Vec<DrawIndexedIndirectArgs>,
    runs: Vec<Run>,
    /// Where the current pass begins.
    first_run: usize,
}

impl Draws {
    pub fn clear(&mut self) {
        self.list.clear();
        self.runs.clear();
        self.first_run = 0;
    }

    /// Adds an instance to the current pass. This continues the draw before it if it is the
    /// next instance of the same thing.
    pub fn add(
        &mut self,
        mut state: DrawState,
        indices: Range<u32>,
        base_vertex: i32,
        instance: u32,
    ) {
        if state.look.needs() == Needs::Shape {
            state.materials = 0;
        }
        let index_count = indices.end - indices.start;
        let in_pass = self.runs.len() > self.first_run;
        let same = self
            .runs
            .last_mut()
            .filter(|run| in_pass && run.state == state);
        if let (Some(_), Some(last)) = (&same, self.list.last_mut())
            && last.first_index == indices.start
            && last.index_count == index_count
            && last.base_vertex == base_vertex
            && last.first_instance + last.instance_count == instance
        {
            last.instance_count += 1;
            return;
        }
        let i = self.list.len() as u32;
        self.list.push(DrawIndexedIndirectArgs {
            index_count,
            instance_count: 1,
            first_index: indices.start,
            base_vertex,
            first_instance: instance,
        });
        match same {
            Some(run) => run.draws.end = i + 1,
            None => self.runs.push(Run {
                state,
                draws: i..i + 1,
            }),
        }
    }

    /// Ends the current pass and returns its runs.
    pub fn end_pass(&mut self) -> Runs {
        let start = std::mem::replace(&mut self.first_run, self.runs.len());
        start..self.runs.len()
    }

    pub fn runs(&self, runs: Runs) -> &[Run] {
        &self.runs[runs]
    }

    fn draws_of(&self, run: &Run) -> &[DrawIndexedIndirectArgs] {
        &self.list[run.draws.start as usize..run.draws.end as usize]
    }

    /// How many draws and triangles there are in a pass.
    pub fn count(&self, runs: Runs) -> (usize, u64) {
        let draws = self.runs(runs).iter().flat_map(|run| self.draws_of(run));
        draws.fold((0, 0), |(draws, triangles), draw| {
            let each = u64::from(draw.index_count / 3);
            (draws + 1, triangles + each * u64::from(draw.instance_count))
        })
    }
}

/// How the draws get to the GPU, from the best to the worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Submission {
    /// The GPU reads the list and how long it is. wgpu does not check the list, which saves
    /// more time. That is fine, since it only comes from here.
    Counted,
    /// The GPU reads the list.
    Listed,
    /// Each draw is a command.
    OneByOne,
}

impl Submission {
    /// Used if they are there.
    pub const FEATURES: wgpu::Features =
        wgpu::Features::MULTI_DRAW_INDIRECT_COUNT.union(wgpu::Features::INDIRECT_FIRST_INSTANCE);

    /// The best that a device can do.
    pub fn of(device: &wgpu::Device) -> Self {
        let features = device.features();
        // Without this, every list would have to start at the first instance.
        if !features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE) {
            return Self::OneByOne;
        }
        match features.contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT) {
            true => Self::Counted,
            false => Self::Listed,
        }
    }
}

const DRAW_SIZE: u64 = size_of::<DrawIndexedIndirectArgs>() as u64;
const COUNT_SIZE: u64 = size_of::<u32>() as u64;

/// The list on the GPU.
pub(crate) struct DrawBuffers {
    submission: Submission,
    list: wgpu::Buffer,
    /// How many draws each run has.
    counts: wgpu::Buffer,
}

impl DrawBuffers {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            submission: Submission::of(device),
            list: create_buffer(device, 256 * DRAW_SIZE),
            counts: create_buffer(device, 256 * COUNT_SIZE),
        }
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, draws: &Draws) {
        if self.submission == Submission::OneByOne {
            return;
        }
        write(
            device,
            queue,
            &mut self.list,
            bytemuck::cast_slice(&draws.list),
        );
        if self.submission == Submission::Counted {
            let counts = draws.runs.iter().map(|run| run.draws.end - run.draws.start);
            let counts: Vec<u32> = counts.collect();
            write(
                device,
                queue,
                &mut self.counts,
                bytemuck::cast_slice(&counts),
            );
        }
    }

    /// Draws a run, for which everything has to be set already.
    pub fn draw(&self, pass: &mut RenderPass, draws: &Draws, index: usize) {
        let run = &draws.runs[index];
        let count = run.draws.end - run.draws.start;
        let offset = u64::from(run.draws.start) * DRAW_SIZE;
        match self.submission {
            // A list is not worth it for one.
            _ if count == 1 => {}
            Submission::Counted => {
                let count_offset = index as u64 * COUNT_SIZE;
                pass.multi_draw_indexed_indirect_count(
                    &self.list,
                    offset,
                    &self.counts,
                    count_offset,
                    count,
                );
                return;
            }
            Submission::Listed => {
                pass.multi_draw_indexed_indirect(&self.list, offset, count);
                return;
            }
            Submission::OneByOne => {}
        }
        for draw in draws.draws_of(run) {
            let indices = draw.first_index..draw.first_index + draw.index_count;
            let instances = draw.first_instance..draw.first_instance + draw.instance_count;
            pass.draw_indexed(indices, draw.base_vertex, instances);
        }
    }
}

fn write(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &mut wgpu::Buffer, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if bytes.len() as u64 > buffer.size() {
        // Growing geometrically keeps reallocation rare as a scene fills up.
        *buffer = create_buffer(device, (bytes.len() as u64).next_power_of_two());
    }
    queue.write_buffer(buffer, 0, bytes);
}

fn create_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("draws"),
        size,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: MeshSource = MeshSource {
        page: 0,
        moved: false,
    };

    fn state(look: Look, materials: u32) -> DrawState {
        DrawState {
            look,
            source: SOURCE,
            materials,
        }
    }

    const COLOR: Look = Look::Color {
        mirrored: false,
        double_sided: false,
    };

    /// Of each run in a pass, the first instance and the number of instances of every draw.
    fn instances(draws: &Draws, runs: Runs) -> Vec<Vec<(u32, u32)>> {
        let of_run = |run| {
            let draws = draws.draws_of(run).iter();
            draws
                .map(|d| (d.first_instance, d.instance_count))
                .collect()
        };
        draws.runs(runs).iter().map(of_run).collect()
    }

    #[test]
    fn neighbors_with_the_same_mesh_become_one_draw() {
        let mut draws = Draws::default();
        // There is a gap after the third one, and then another mesh.
        for (indices, instance) in [(0..6, 0), (0..6, 1), (0..6, 2), (0..6, 4), (6..9, 5)] {
            draws.add(state(COLOR, 0), indices, 7, instance);
        }
        draws.add(state(COLOR, 0), 6..9, 8, 6);
        let pass = draws.end_pass();
        assert_eq!(draws.count(pass.clone()), (4, 2 * 4 + 2));
        assert_eq!(instances(&draws, pass), [[(0, 3), (4, 1), (5, 1), (6, 1)]]);
    }

    #[test]
    fn a_run_ends_when_the_state_changes() {
        let mut draws = Draws::default();
        let moved = DrawState {
            source: MeshSource {
                moved: true,
                ..SOURCE
            },
            ..state(COLOR, 1)
        };
        let mirrored = Look::Color {
            mirrored: true,
            double_sided: false,
        };
        let states = [
            state(COLOR, 0),
            state(COLOR, 0),
            state(COLOR, 1),
            moved,
            state(mirrored, 1),
            state(COLOR, 0),
        ];
        for (i, state) in (0..).zip(states) {
            draws.add(state, i * 3..i * 3 + 3, 0, i);
        }
        let pass = draws.end_pass();
        let lengths: Vec<_> = instances(&draws, pass).iter().map(Vec::len).collect();
        assert_eq!(lengths, [2, 1, 1, 1, 1]);
    }

    #[test]
    fn shadows_without_holes_ignore_the_material() {
        for (cutout, runs) in [(false, 1), (true, 3)] {
            let mut draws = Draws::default();
            for i in 0..3 {
                draws.add(state(Look::Shadow { cutout }, i), 0..3, 0, i);
            }
            let pass = draws.end_pass();
            assert_eq!(pass.len(), runs);
            // All of them are the same mesh.
            assert_eq!(draws.count(pass), (runs, 3));
        }
    }

    #[test]
    fn passes_do_not_continue_each_other() {
        let mut draws = Draws::default();
        draws.add(state(COLOR, 0), 0..3, 0, 0);
        let first = draws.end_pass();
        let empty = draws.end_pass();
        draws.add(state(COLOR, 0), 0..3, 0, 1);
        let last = draws.end_pass();
        assert_eq!((first, empty, last.clone()), (0..1, 1..1, 1..2));
        assert_eq!(instances(&draws, last), [[(1, 1)]]);
        draws.clear();
        assert_eq!(draws.end_pass(), 0..0);
    }
}
