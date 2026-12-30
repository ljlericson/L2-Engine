//! Finds out where the time of each frame goes.
//!
//! The engine measures its own work. To see parts of a game as well, put a [`scope`] around
//! them:
//!
//! ```
//! use l2_engine::profiler;
//!
//! fn think() {
//!     let _scope = profiler::scope("thinking");
//!     // Everything until the end of this function is measured, and scopes in here
//!     // become parts of this one.
//! }
//! ```
//!
//! [`Engine::show_profiler`](crate::Engine::show_profiler) shows the result.

use std::{
    cell::RefCell,
    collections::VecDeque,
    marker::PhantomData,
    time::{Duration, Instant},
};

use l2_render::FrameStats;

/// Averages and maxima are about this many frames.
const WINDOW: usize = 120;
/// How many frames the graph shows.
const GRAPH: usize = 240;
/// The part of a frame in which the processor has nothing to do.
pub(crate) const WAITING: &str = "waiting for the screen";

thread_local! {
    /// `None` if nothing is measured, which includes threads other than the main one.
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

/// Measures the time until the returned value is dropped, and adds it to other scopes of the
/// same name within the same scope. This takes almost no time, least of all if the
/// [`Profiler`] is not enabled.
///
/// Only the thread that runs the [`Game`](crate::Game) is measured.
#[must_use = "it measures the time until it is dropped, so give it a name such as `_scope`"]
pub fn scope(name: &'static str) -> Scope {
    let open = RECORDER.with_borrow_mut(|recorder| recorder.as_mut().map(|r| r.open(name)));
    Scope {
        open,
        _not_send: PhantomData,
    }
}

/// Returned by [`scope`].
pub struct Scope {
    open: Option<Open>,
    _not_send: PhantomData<*const ()>,
}

struct Open {
    /// Scopes can outlive the frame they began in, which then ignores them.
    frame: u64,
    node: usize,
    start: Instant,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(open) = &self.open {
            RECORDER.with_borrow_mut(|recorder| {
                if let Some(recorder) = recorder {
                    recorder.close(open);
                }
            });
        }
    }
}

/// The scopes of one frame.
#[derive(Default)]
struct Recorder {
    frame: u64,
    nodes: Vec<Node>,
    /// The innermost scope that has not ended.
    current: Option<usize>,
}

struct Node {
    name: &'static str,
    parent: Option<usize>,
    time: Duration,
}

impl Recorder {
    fn open(&mut self, name: &'static str) -> Open {
        let parent = self.current;
        let known = self
            .nodes
            .iter()
            .position(|node| node.name == name && node.parent == parent);
        let node = known.unwrap_or_else(|| {
            self.nodes.push(Node {
                name,
                parent,
                time: Duration::ZERO,
            });
            self.nodes.len() - 1
        });
        self.current = Some(node);
        Open {
            frame: self.frame,
            node,
            start: Instant::now(),
        }
    }

    fn close(&mut self, open: &Open) {
        if open.frame == self.frame {
            let node = &mut self.nodes[open.node];
            node.time += open.start.elapsed();
            self.current = node.parent;
        }
    }

    /// All scopes, each followed by those inside of it.
    fn finish(&self) -> Vec<(Vec<&'static str>, f32)> {
        let mut result = Vec::new();
        self.visit(None, &mut Vec::new(), &mut result);
        result
    }

    fn visit(
        &self,
        parent: Option<usize>,
        path: &mut Vec<&'static str>,
        result: &mut Vec<(Vec<&'static str>, f32)>,
    ) {
        for (i, node) in self.nodes.iter().enumerate() {
            if node.parent == parent {
                path.push(node.name);
                result.push((path.clone(), milliseconds(node.time)));
                self.visit(Some(i), path, result);
                path.pop();
            }
        }
    }
}

fn milliseconds(time: Duration) -> f32 {
    time.as_secs_f32() * 1000.0
}

/// A part of the frame, over the last two seconds or so.
#[derive(Clone, Debug)]
pub struct Section {
    /// Ends with its own name. The others are what it is a part of.
    path: Vec<&'static str>,
    /// In milliseconds, one for each frame, ending with the latest.
    samples: VecDeque<f32>,
    /// For how many frames it has not happened.
    missing: usize,
}

impl Section {
    pub fn name(&self) -> &'static str {
        self.path.last().copied().unwrap_or_default()
    }

    /// 0 for those that are not part of another one.
    pub fn depth(&self) -> usize {
        self.path.len() - 1
    }

    /// In milliseconds per frame.
    pub fn average(&self) -> f32 {
        average(&self.samples)
    }

    /// The most that it took in one frame, in milliseconds.
    pub fn maximum(&self) -> f32 {
        maximum(&self.samples)
    }
}

fn average(samples: &VecDeque<f32>) -> f32 {
    samples.iter().sum::<f32>() / samples.len().max(1) as f32
}

fn maximum(samples: &VecDeque<f32>) -> f32 {
    samples.iter().copied().fold(0.0, f32::max)
}

fn push(samples: &mut VecDeque<f32>, value: f32, most: usize) {
    if samples.len() >= most {
        samples.pop_front();
    }
    samples.push_back(value);
}

/// The history of all sections.
#[derive(Default)]
struct Timeline {
    /// Each is followed by its parts.
    sections: Vec<Section>,
    frames: usize,
}

impl Timeline {
    /// Each part of the frame must be followed by its own parts.
    fn add(&mut self, frame: Vec<(Vec<&'static str>, f32)>) {
        for section in &mut self.sections {
            push(&mut section.samples, 0.0, WINDOW);
            section.missing += 1;
        }
        self.frames = (self.frames + 1).min(WINDOW);
        // Where the next one belongs if it is new.
        let mut next = 0;
        let mut previous = Vec::new();
        for (path, time) in frame {
            let known = self.sections.iter().position(|known| known.path == path);
            let place = known.unwrap_or_else(|| {
                // The parts of what came before stay with it.
                let sibling = &previous[..path.len().min(previous.len())];
                if sibling.len() == path.len() {
                    let rest = &self.sections[next..];
                    next += rest
                        .iter()
                        .take_while(|section| section.path.starts_with(sibling))
                        .count();
                }
                let section = Section {
                    path: path.clone(),
                    samples: VecDeque::from(vec![0.0; self.frames]),
                    missing: 0,
                };
                self.sections.insert(next, section);
                next
            });
            let section = &mut self.sections[place];
            section.missing = 0;
            if let Some(latest) = section.samples.back_mut() {
                *latest += time;
            }
            next = place + 1;
            previous = path;
        }
        self.sections.retain(|section| section.missing < WINDOW);
    }

    /// The time of all sections that are not part of others, except for waiting.
    fn total(&self) -> f32 {
        let sections = self.sections.iter();
        let busy = sections.filter(|section| section.depth() == 0 && section.name() != WAITING);
        busy.map(Section::average).sum()
    }
}

/// Measures frames. See the [module](self).
#[derive(Default)]
pub struct Profiler {
    /// Whether to find out what the time is spent on. Otherwise, only the length of whole
    /// frames is known.
    pub enabled: bool,
    /// From the start of each frame to the next, in milliseconds.
    frames: VecDeque<f32>,
    cpu: Timeline,
    gpu: Timeline,
    number: u64,
}

impl Profiler {
    /// `delta` is the time since the previous frame started.
    pub(crate) fn start_frame(&mut self, delta: Duration) {
        if self.number > 0 {
            push(&mut self.frames, milliseconds(delta), GRAPH);
        }
        self.number += 1;
        let recorder = self.enabled.then(|| Recorder {
            frame: self.number,
            ..Default::default()
        });
        RECORDER.set(recorder);
        if !self.enabled {
            self.cpu = Timeline::default();
            self.gpu = Timeline::default();
        }
    }

    pub(crate) fn end_frame(&mut self) {
        if let Some(recorder) = RECORDER.take() {
            self.cpu.add(recorder.finish());
        }
    }

    pub(crate) fn add_gpu_frame(&mut self, parts: Vec<(&'static str, Duration)>) {
        let parts = parts.into_iter();
        let parts = parts.map(|(name, time)| (vec![name], milliseconds(time)));
        self.gpu.add(parts.collect());
    }

    /// From one frame to the next, in milliseconds. This includes waiting for the screen.
    pub fn average_frame(&self) -> f32 {
        let latest = self.frames.iter().rev().take(WINDOW);
        average(&latest.copied().collect())
    }

    /// The longest of the latest frames, in milliseconds.
    pub fn longest_frame(&self) -> f32 {
        let latest = self.frames.iter().rev().take(WINDOW);
        maximum(&latest.copied().collect())
    }

    /// What the processor does. Each section is followed by its parts.
    pub fn cpu(&self) -> &[Section] {
        &self.cpu.sections
    }

    /// What the graphics card does, or nothing if it cannot measure that.
    pub fn gpu(&self) -> &[Section] {
        &self.gpu.sections
    }

    pub(crate) fn show(&self, ui: &mut egui::Ui, stats: FrameStats) {
        let (average, longest) = (self.average_frame(), self.longest_frame());
        let rate = 1000.0 / average.max(f32::MIN_POSITIVE);
        ui.label(format!(
            "{average:.1} ms per frame ({rate:.0} FPS), longest {longest:.1} ms"
        ));
        show_graph(ui, &self.frames);
        let FrameStats {
            objects,
            in_view,
            only_shadows,
            draw_calls,
            triangles,
            size: (width, height),
        } = stats;
        ui.label(format!(
            "{in_view} of {objects} objects in view, {only_shadows} only for shadows"
        ));
        ui.label(format!(
            "{draw_calls} draw calls, {:.2} million triangles",
            triangles as f64 / 1e6
        ));
        ui.label(format!("{width} × {height} pixels"));
        if !self.enabled {
            return;
        }
        show_timeline(ui, "Processor", &self.cpu);
        show_timeline(ui, "Graphics card", &self.gpu);
        if self.gpu.sections.is_empty() {
            ui.weak("This graphics card or driver cannot measure time.");
        }
    }
}

/// Draws a bar for each frame.
fn show_graph(ui: &mut egui::Ui, frames: &VecDeque<f32>) {
    use egui::{Color32, Rect, pos2, vec2};

    /// In milliseconds. Longer frames are cut off.
    const TOP: f32 = 40.0;
    let size = vec2(ui.available_width().min(320.0), 60.0);
    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 2.0, ui.visuals().extreme_bg_color);
    let height = |time: f32| area.height() * (time / TOP).min(1.0);
    let width = area.width() / GRAPH as f32;
    for (i, time) in frames.iter().rev().enumerate() {
        let right = area.right() - i as f32 * width;
        let bar = Rect::from_min_max(
            pos2(right - width, area.bottom() - height(*time)),
            pos2(right, area.bottom()),
        );
        let color = match time {
            // A little late is still in time for the next picture.
            ..17.5 => Color32::from_rgb(90, 180, 110),
            ..34.0 => Color32::from_rgb(220, 170, 60),
            _ => Color32::from_rgb(220, 80, 70),
        };
        painter.rect_filled(bar, 0.0, color);
    }
    for rate in [60.0, 30.0] {
        let y = area.bottom() - height(1000.0 / rate);
        let color = ui.visuals().weak_text_color();
        painter.hline(area.x_range(), y, (1.0, color));
        let font = egui::FontId::proportional(9.0);
        let text = format!("{rate} FPS");
        painter.text(
            pos2(area.left() + 3.0, y - 1.0),
            egui::Align2::LEFT_BOTTOM,
            text,
            font,
            color,
        );
    }
}

fn show_timeline(ui: &mut egui::Ui, title: &str, timeline: &Timeline) {
    if timeline.sections.is_empty() {
        return;
    }
    let number = |ui: &mut egui::Ui, time: f32| {
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(layout, |ui| ui.monospace(format!("{time:.2}")));
    };
    let header = format!("{title}: {:.1} ms", timeline.total());
    let header = egui::CollapsingHeader::new(header).id_salt(title);
    header.show(ui, |ui| {
        egui::Grid::new(title).striped(true).show(ui, |ui| {
            ui.weak("in milliseconds");
            ui.weak("average");
            ui.weak("longest");
            ui.end_row();
            for section in &timeline.sections {
                ui.horizontal(|ui| {
                    ui.add_space(12.0 * section.depth() as f32);
                    match section.name() == WAITING {
                        true => ui.weak(WAITING),
                        false => ui.label(section.name()),
                    }
                });
                number(ui, section.average());
                number(ui, section.maximum());
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sections: &[Section]) -> Vec<String> {
        sections.iter().map(|s| s.path.join("/")).collect()
    }

    fn frame(paths: &[(&'static str, f32)]) -> Vec<(Vec<&'static str>, f32)> {
        let split = |(path, time): &(&'static str, f32)| (path.split('/').collect(), *time);
        paths.iter().map(split).collect()
    }

    #[test]
    fn scopes_become_parts_of_the_scope_they_are_in() {
        let mut profiler = Profiler {
            enabled: true,
            ..Default::default()
        };
        let part = |name| {
            let _scope = scope(name);
            std::thread::sleep(Duration::from_millis(2));
        };
        profiler.start_frame(Duration::ZERO);
        for _ in 0..3 {
            let _step = scope("step");
            part("physics");
            part("game");
        }
        part("game");
        profiler.end_frame();
        // It is not measured outside of a frame.
        part("nothing");

        let expected = ["step", "step/physics", "step/game", "game"];
        assert_eq!(names(profiler.cpu()), expected);
        let [step, physics, inner, outer] = [0, 1, 2, 3].map(|i| profiler.cpu()[i].average());
        assert!(physics >= 6.0 && inner >= 6.0 && outer >= 2.0);
        assert!(step >= physics + inner);
        assert_eq!(profiler.cpu()[1].depth(), 1);
        assert_eq!(profiler.cpu.total(), step + outer);
    }

    #[test]
    fn nothing_is_recorded_while_disabled() {
        let mut profiler = Profiler::default();
        for _ in 0..3 {
            profiler.start_frame(Duration::from_millis(10));
            drop(scope("something"));
            profiler.end_frame();
        }
        assert!(profiler.cpu().is_empty());
        assert_eq!(profiler.average_frame(), 10.0);
    }

    #[test]
    fn a_scope_that_outlives_its_frame_is_ignored() {
        let mut profiler = Profiler {
            enabled: true,
            ..Default::default()
        };
        profiler.start_frame(Duration::ZERO);
        let long = scope("long");
        profiler.end_frame();
        profiler.start_frame(Duration::ZERO);
        let _other = scope("other");
        drop(long);
        drop(scope("part"));
        profiler.end_frame();
        assert_eq!(names(profiler.cpu()), ["other", "other/part", "long"]);
    }

    #[test]
    fn new_sections_appear_in_order_and_unused_ones_disappear() {
        let mut timeline = Timeline::default();
        timeline.add(frame(&[("a", 4.0), ("a/x", 1.0), ("c", 2.0)]));
        timeline.add(frame(&[("a", 8.0), ("b", 1.0), ("b/y", 1.0), ("c", 2.0)]));
        let sections = &timeline.sections;
        assert_eq!(names(sections), ["a", "a/x", "b", "b/y", "c"]);
        let times = sections.iter().map(|s| (s.average(), s.maximum()));
        let times: Vec<_> = times.collect();
        assert_eq!(times[0], (6.0, 8.0));
        // It counts as zero in frames without it.
        assert_eq!(times[1], (0.5, 1.0));
        assert_eq!(times[2], (0.5, 1.0));
        assert_eq!(timeline.total(), 6.0 + 0.5 + 2.0);

        for _ in 0..WINDOW {
            timeline.add(frame(&[("c", 3.0)]));
        }
        assert_eq!(names(&timeline.sections), ["c"]);
        assert_eq!(timeline.sections[0].average(), 3.0);
        assert_eq!(timeline.sections[0].samples.len(), WINDOW);
    }
}
