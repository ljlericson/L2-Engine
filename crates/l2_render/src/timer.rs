//! Measures how long the processor and the GPU take for the parts of a frame.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

/// The most that a frame can be divided into.
const MAX_PARTS: u32 = 31;
const SIZE: u64 = (MAX_PARTS as u64 + 1) * size_of::<u64>() as u64;
/// The GPU is a few frames behind. If all of these are in use, a frame is not measured.
const FRAMES: usize = 4;

const WAITING: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

/// What each part of a frame is called, and how long it took.
pub(crate) type Times = Vec<(&'static str, Duration)>;

/// Measures the processor. This takes so little time that it is always on.
#[derive(Default)]
pub(crate) struct CpuTimer {
    /// When the current part began.
    start: Option<Instant>,
    times: Times,
}

impl CpuTimer {
    /// Starts to measure the first part of a frame.
    pub fn start(&mut self) {
        self.times.clear();
        self.start = Some(Instant::now());
    }

    /// Ends a part, which began where the previous one ended. Parts with the same name are
    /// added up.
    pub fn end_part(&mut self, name: &'static str) {
        let now = Instant::now();
        let start = self.start.replace(now).unwrap_or(now);
        let time = now - start;
        match self.times.iter_mut().find(|(known, _)| *known == name) {
            Some((_, sum)) => *sum += time,
            None => self.times.push((name, time)),
        }
    }

    pub fn times(&self) -> &[(&'static str, Duration)] {
        &self.times
    }
}

pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f32,
    free: Vec<wgpu::Buffer>,
    /// Oldest first.
    pending: VecDeque<Pending>,
    /// The parts of the frame that is being recorded, if it is measured.
    current: Option<Vec<&'static str>>,
}

struct Pending {
    buffer: wgpu::Buffer,
    parts: Vec<&'static str>,
    /// Whether the buffer will be readable once the GPU is done.
    requested: bool,
    state: Arc<AtomicU8>,
}

impl GpuTimer {
    /// `None` if the GPU cannot measure time.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        let period = queue.get_timestamp_period();
        if !device.features().contains(needed) || period <= 0.0 {
            return None;
        }
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("times"),
                size: SIZE,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("times"),
                ty: wgpu::QueryType::Timestamp,
                count: MAX_PARTS + 1,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            period,
            free: (0..FRAMES)
                .map(|_| buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST))
                .collect(),
            pending: VecDeque::new(),
            current: None,
        })
    }

    /// Starts to measure the first part of a frame.
    pub fn start(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.current = (!self.free.is_empty()).then(Vec::new);
        if self.current.is_some() {
            encoder.write_timestamp(&self.queries, 0);
        }
    }

    /// Ends a part, which began where the previous one ended.
    pub fn end_part(&mut self, encoder: &mut wgpu::CommandEncoder, name: &'static str) {
        if let Some(parts) = &mut self.current
            && parts.len() < MAX_PARTS as usize
        {
            parts.push(name);
            encoder.write_timestamp(&self.queries, parts.len() as u32);
        }
    }

    /// Ends the frame. Once `encoder` is submitted, [`submitted`](Self::submitted) must be
    /// called.
    pub fn finish(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(parts) = self.current.take() else {
            return;
        };
        let Some(buffer) = self.free.pop() else {
            return;
        };
        let count = parts.len() as u32 + 1;
        encoder.resolve_query_set(&self.queries, 0..count, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &buffer, 0, SIZE);
        self.pending.push_back(Pending {
            buffer,
            parts,
            requested: false,
            state: Arc::new(AtomicU8::new(WAITING)),
        });
    }

    pub fn submitted(&mut self) {
        for pending in self.pending.iter_mut().filter(|p| !p.requested) {
            pending.requested = true;
            let state = pending.state.clone();
            let done = move |result: Result<_, _>| {
                let result = if result.is_ok() { READY } else { FAILED };
                state.store(result, Ordering::Release);
            };
            pending.buffer.map_async(wgpu::MapMode::Read, .., done);
        }
    }

    /// Returns the oldest frame that has not been returned yet, if the GPU is done with it.
    pub fn take(&mut self, device: &wgpu::Device) -> Option<Times> {
        // This does not wait. If something is wrong, drawing will report it.
        let _ = device.poll(wgpu::PollType::Poll);
        let state = self.pending.front()?.state.load(Ordering::Acquire);
        if state == WAITING {
            return None;
        }
        let Pending { buffer, parts, .. } = self.pending.pop_front()?;
        let mut times = Vec::new();
        if state == READY {
            if let Ok(data) = buffer.get_mapped_range(..) {
                let ticks: Vec<u64> = bytemuck::pod_collect_to_vec(&data);
                times = to_times(&parts, &ticks, self.period);
            }
            buffer.unmap();
        }
        self.free.push(buffer);
        Some(times)
    }
}

fn to_times(parts: &[&'static str], ticks: &[u64], period: f32) -> Times {
    let time = |pair: &[u64]| {
        // Some drivers let the clock jump back a little.
        let ticks = pair[1].saturating_sub(pair[0]);
        Duration::from_nanos((ticks as f64 * f64::from(period)) as u64)
    };
    let times = ticks.windows(2).map(time);
    parts.iter().copied().zip(times).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_become_the_time_of_each_part() {
        let times = to_times(&["a", "b", "c"], &[100, 150, 140, 1140, 7, 7], 2.0);
        let nanoseconds = [("a", 100), ("b", 0), ("c", 2000)];
        let expected = nanoseconds.map(|(name, time)| (name, Duration::from_nanos(time)));
        assert_eq!(times, expected);
    }

    #[test]
    fn parts_with_the_same_name_are_added_up() {
        let mut timer = CpuTimer::default();
        for _ in 0..2 {
            timer.start();
            for name in ["a", "b", "a"] {
                std::thread::sleep(Duration::from_millis(2));
                timer.end_part(name);
            }
        }
        let names: Vec<_> = timer.times().iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["a", "b"]);
        assert!(timer.times()[0].1 >= Duration::from_millis(4));
    }
}
