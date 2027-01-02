//! Keeps the vertices and indices of all meshes in a few large buffers.
//!
//! Switching to another buffer costs time on the processor, and only meshes in the same
//! buffers can be drawn by the same command.

use std::ops::Range;

use crate::Vertex;

/// Hands out parts of something that is counted in equal pieces.
#[derive(Debug, Default)]
pub(crate) struct Allocator {
    size: u32,
    /// What nobody uses, sorted, and never two parts that touch each other.
    free: Vec<Range<u32>>,
}

impl Allocator {
    pub fn new(size: u32) -> Self {
        let mut allocator = Self::default();
        allocator.grow(size);
        allocator
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// Returns a part with this length, or `None` if there is no gap that is large enough.
    pub fn allocate(&mut self, length: u32) -> Option<Range<u32>> {
        if length == 0 {
            return Some(0..0);
        }
        // The smallest one that fits, so that large gaps remain for large meshes.
        let gaps = self.free.iter().enumerate();
        let fitting = gaps.filter(|(_, gap)| gap.end - gap.start >= length);
        let (i, _) = fitting.min_by_key(|(_, gap)| gap.end - gap.start)?;
        let gap = &mut self.free[i];
        let part = gap.start..gap.start + length;
        gap.start = part.end;
        if gap.start == gap.end {
            self.free.remove(i);
        }
        Some(part)
    }

    /// Takes back a part that was [allocated](Self::allocate).
    pub fn free(&mut self, part: Range<u32>) {
        if part.is_empty() {
            return;
        }
        let i = self.free.partition_point(|gap| gap.start < part.start);
        debug_assert!(i == 0 || self.free[i - 1].end <= part.start, "freed twice");
        debug_assert!(
            self.free.get(i).is_none_or(|next| part.end <= next.start),
            "freed twice"
        );
        self.free.insert(i, part);
        if self
            .free
            .get(i + 1)
            .is_some_and(|next| next.start == self.free[i].end)
        {
            self.free[i].end = self.free.remove(i + 1).end;
        }
        if i > 0 && self.free[i - 1].end == self.free[i].start {
            self.free[i - 1].end = self.free.remove(i).end;
        }
    }

    /// Adds more at the end.
    pub fn grow(&mut self, size: u32) {
        let old = std::mem::replace(&mut self.size, size);
        debug_assert!(old <= size);
        self.free(old..size);
    }

    /// The size that it needs so that a part with this length fits for sure. Doubling it keeps
    /// growing rare. `None` if that would be more than `most`.
    fn size_for(&self, length: u32, most: u32) -> Option<u32> {
        let needed = self.size.checked_add(length).filter(|size| *size <= most)?;
        Some(needed.max(self.size.saturating_mul(2)).min(most))
    }
}

/// Larger buffers would take long to copy when they grow.
const LARGEST: u64 = 256 << 20;
const FIRST_VERTICES: u32 = 1 << 16;
const FIRST_INDICES: u32 = 1 << 18;

/// A buffer that is shared by many meshes.
struct Shared {
    buffer: wgpu::Buffer,
    /// In bytes, of each vertex or index.
    stride: u64,
    allocator: Allocator,
}

impl Shared {
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, stride: u64, size: u32) -> Self {
        Self {
            buffer: create_buffer(device, usage, u64::from(size) * stride),
            stride,
            allocator: Allocator::new(size),
        }
    }

    /// The most that it may grow to.
    fn most(&self, device: &wgpu::Device) -> u32 {
        (LARGEST.min(device.limits().max_buffer_size) / self.stride) as u32
    }

    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: u32) {
        let old = &self.buffer;
        let new = create_buffer(device, old.usage(), u64::from(size) * self.stride);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grow meshes"),
        });
        encoder.copy_buffer_to_buffer(old, 0, &new, 0, old.size());
        // This also finishes what was written to the old buffer before.
        queue.submit([encoder.finish()]);
        self.buffer = new;
        self.allocator.grow(size);
    }

    fn write(&self, queue: &wgpu::Queue, start: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, u64::from(start) * self.stride, bytes);
        }
    }
}

fn create_buffer(device: &wgpu::Device, usage: wgpu::BufferUsages, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("meshes"),
        size,
        usage: usage | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Vertices together with the indices that refer to them.
struct Page {
    vertices: Shared,
    indices: Shared,
}

impl Page {
    fn new(device: &wgpu::Device, vertices: u32, indices: u32) -> Self {
        let (vertex, index) = (wgpu::BufferUsages::VERTEX, wgpu::BufferUsages::INDEX);
        let vertex_size = size_of::<Vertex>() as u64;
        Self {
            vertices: Shared::new(device, vertex, vertex_size, vertices),
            indices: Shared::new(device, index, size_of::<u32>() as u64, indices),
        }
    }

    fn allocate(&mut self, vertices: u32, indices: u32) -> Option<(Range<u32>, Range<u32>)> {
        let vertices = self.vertices.allocator.allocate(vertices)?;
        match self.indices.allocator.allocate(indices) {
            Some(indices) => Some((vertices, indices)),
            None => {
                self.vertices.allocator.free(vertices);
                None
            }
        }
    }

    /// Makes room for a mesh. Returns whether that is possible.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: u32,
        indices: u32,
    ) -> bool {
        let parts = [(&mut self.vertices, vertices), (&mut self.indices, indices)];
        let parts = parts.map(|(shared, length)| {
            let size = match shared.allocator.allocate(length) {
                Some(part) => {
                    shared.allocator.free(part);
                    Some(shared.allocator.size())
                }
                None => shared.allocator.size_for(length, shared.most(device)),
            };
            (shared, size)
        });
        if parts.iter().any(|(_, size)| size.is_none()) {
            return false;
        }
        for (shared, size) in parts {
            if let Some(size) = size.filter(|size| *size > shared.allocator.size()) {
                shared.grow(device, queue, size);
            }
        }
        true
    }
}

/// Where a mesh is.
#[derive(Debug)]
pub(crate) struct MeshPlace {
    pub page: u32,
    pub vertices: Range<u32>,
    pub indices: Range<u32>,
}

#[derive(Default)]
pub(crate) struct MeshBuffers {
    /// Usually only one. There are more if it would become too large.
    pages: Vec<Page>,
}

impl MeshBuffers {
    pub fn add(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[Vertex],
        indices: &[u32],
    ) -> MeshPlace {
        let counts = (vertices.len() as u32, indices.len() as u32);
        let place = self.allocate(device, queue, counts);
        let page = &self.pages[place.page as usize];
        let (vertices, indices) = (
            bytemuck::cast_slice(vertices),
            bytemuck::cast_slice(indices),
        );
        page.vertices.write(queue, place.vertices.start, vertices);
        page.indices.write(queue, place.indices.start, indices);
        place
    }

    fn allocate(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (vertices, indices): (u32, u32),
    ) -> MeshPlace {
        let place = |page: usize, (vertices, indices)| MeshPlace {
            page: page as u32,
            vertices,
            indices,
        };
        for (i, page) in self.pages.iter_mut().enumerate() {
            if let Some(parts) = page.allocate(vertices, indices) {
                return place(i, parts);
            }
        }
        for (i, page) in self.pages.iter_mut().enumerate() {
            if page.grow(device, queue, vertices, indices)
                && let Some(parts) = page.allocate(vertices, indices)
            {
                return place(i, parts);
            }
        }
        // A huge mesh gets one of its own.
        let (vertex_count, index_count) =
            (vertices.max(FIRST_VERTICES), indices.max(FIRST_INDICES));
        let mut page = Page::new(device, vertex_count, index_count);
        let parts = page.allocate(vertices, indices);
        self.pages.push(page);
        place(
            self.pages.len() - 1,
            parts.expect("the page was made for this mesh"),
        )
    }

    /// Makes the place free for others. Frames that were submitted before still see what was
    /// there.
    pub fn remove(&mut self, place: MeshPlace) {
        let page = &mut self.pages[place.page as usize];
        page.vertices.allocator.free(place.vertices);
        page.indices.allocator.free(place.indices);
    }

    pub fn vertices(&self, page: u32) -> &wgpu::Buffer {
        &self.pages[page as usize].vertices.buffer
    }

    pub fn indices(&self, page: u32) -> &wgpu::Buffer {
        &self.pages[page as usize].indices.buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_never_overlap_and_neighbors_merge_again() {
        let mut allocator = Allocator::new(100);
        let parts: Vec<_> = [30, 30, 40].map(|n| allocator.allocate(n)).into();
        assert_eq!(parts, [Some(0..30), Some(30..60), Some(60..100)]);
        assert_eq!(allocator.allocate(1), None);
        assert_eq!(allocator.allocate(0), Some(0..0));

        allocator.free(0..30);
        allocator.free(60..100);
        // Two gaps of 70 together, but none of them is large enough.
        assert_eq!(allocator.allocate(50), None);
        allocator.free(30..60);
        assert_eq!(allocator.allocate(100), Some(0..100));
    }

    #[test]
    fn the_smallest_gap_that_fits_is_used() {
        let mut allocator = Allocator::new(100);
        for length in [50, 10, 20, 20] {
            allocator.allocate(length);
        }
        allocator.free(0..50);
        allocator.free(60..80);
        assert_eq!(allocator.allocate(15), Some(60..75));
        assert_eq!(allocator.allocate(45), Some(0..45));
    }

    #[test]
    fn growing_extends_the_last_gap() {
        let mut allocator = Allocator::new(10);
        allocator.allocate(6);
        assert_eq!(allocator.allocate(8), None);
        assert_eq!(allocator.size_for(8, 100), Some(20));
        assert_eq!(allocator.size_for(50, 100), Some(60));
        assert_eq!(allocator.size_for(8, 19), Some(19));
        assert_eq!(allocator.size_for(8, 17), None);
        allocator.grow(20);
        assert_eq!(allocator.allocate(14), Some(6..20));
        assert_eq!(allocator.size(), 20);
    }

    #[test]
    fn random_use_keeps_everything_consistent() {
        let mut allocator = Allocator::new(1000);
        let mut used: Vec<Range<u32>> = Vec::new();
        let mut random = 1_u32;
        for _ in 0..5000 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = random >> 16;
            if n.is_multiple_of(2) || used.is_empty() {
                if let Some(part) = allocator.allocate(n % 60 + 1) {
                    assert!(part.end <= allocator.size());
                    let overlaps =
                        |other: &Range<u32>| part.start < other.end && other.start < part.end;
                    assert!(!used.iter().any(overlaps));
                    used.push(part);
                }
            } else {
                allocator.free(used.swap_remove(n as usize % used.len()));
            }
            let sum = |parts: &[Range<u32>]| parts.iter().map(|p| p.end - p.start).sum::<u32>();
            assert_eq!(sum(&allocator.free) + sum(&used), 1000);
            assert!(allocator.free.is_sorted_by(|a, b| a.end < b.start));
        }
        used.into_iter().for_each(|part| allocator.free(part));
        assert_eq!(allocator.free, std::slice::from_ref(&(0..1000)));
    }
}
