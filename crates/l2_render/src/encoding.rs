//! Turns recorded commands into what the GPU understands, on two threads at once.
//!
//! wgpu only notes down what is recorded. The actual work, which includes checking all of it,
//! happens when an encoder is finished. Most of a frame's time in the renderer goes there.

use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread::{self, JoinHandle},
};

/// Another thread that finishes encoders. It ends when this is dropped.
pub(crate) struct Finisher {
    /// `None` if there is no such thread.
    channels: Option<(Sender<wgpu::CommandEncoder>, Receiver<wgpu::CommandBuffer>)>,
    thread: Option<JoinHandle<()>>,
}

/// An encoder that was handed to a [`Finisher`].
#[must_use = "its commands have to be submitted"]
pub(crate) enum Finishing {
    Elsewhere,
    Done(wgpu::CommandBuffer),
}

impl Finisher {
    pub fn new() -> Self {
        let (encoders, jobs) = channel::<wgpu::CommandEncoder>();
        let (done, results) = channel();
        let work = move || {
            for encoder in jobs {
                if done.send(encoder.finish()).is_err() {
                    return;
                }
            }
        };
        let thread = thread::Builder::new()
            .name("commands".to_owned())
            .spawn(work);
        if let Err(error) = &thread {
            log::warn!("commands are encoded by a single thread: {error}");
        }
        Self {
            channels: thread.is_ok().then_some((encoders, results)),
            thread: thread.ok(),
        }
    }

    /// Starts to finish an encoder. Each one has to be [waited](Self::wait) for before the next.
    pub fn start(&self, encoder: wgpu::CommandEncoder) -> Finishing {
        match &self.channels {
            Some((encoders, _)) => match encoders.send(encoder) {
                Ok(()) => Finishing::Elsewhere,
                // The thread is gone, but the encoder comes back.
                Err(error) => Finishing::Done(error.0.finish()),
            },
            None => Finishing::Done(encoder.finish()),
        }
    }

    /// # Panics
    ///
    /// If the other thread did, because something is wrong with the commands.
    pub fn wait(&self, finishing: Finishing) -> wgpu::CommandBuffer {
        match (finishing, &self.channels) {
            (Finishing::Done(commands), _) => commands,
            (Finishing::Elsewhere, Some((_, results))) => {
                results.recv().expect("the commands are not valid")
            }
            (Finishing::Elsewhere, None) => unreachable!("nothing was handed to a thread"),
        }
    }
}

impl Drop for Finisher {
    /// Waits for the thread, so that it uses neither the GPU nor this code afterwards.
    fn drop(&mut self) {
        // It ends when nothing can arrive anymore.
        self.channels = None;
        if let Some(thread) = self.thread.take() {
            // If it panicked, `wait` has already said so.
            let _ = thread.join();
        }
    }
}
