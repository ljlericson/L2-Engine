//! Decodes music on a thread of its own, just in time.

use std::{
    sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    thread,
};

use crate::{Frame, Music, decode::Decoder};

/// Together about 0.7 seconds, so that a busy computer causes no gaps.
const CHUNKS: usize = 8;
const CHUNK_FRAMES: usize = 4096;

/// The end of a stream that the mixer reads from. Nothing in here ever waits.
///
/// The decoding thread ends when this is dropped.
pub(crate) struct Stream {
    pub rate: u32,
    filled: Receiver<Vec<Frame>>,
    /// Returns chunks to be filled again, which avoids allocations.
    empty: SyncSender<Vec<Frame>>,
    chunk: Vec<Frame>,
    next: usize,
}

pub(crate) enum Next {
    Frame(Frame),
    /// The decoder could not keep up.
    Late,
    End,
}

impl Stream {
    pub fn start(music: &Music) -> Self {
        let (fill, filled) = sync_channel(CHUNKS);
        let (empty, emptied) = sync_channel(CHUNKS + 1);
        for _ in 0..CHUNKS {
            let _ = empty.send(Vec::with_capacity(CHUNK_FRAMES * 2));
        }
        let source = music.clone();
        let decode = move || decode(&source, &emptied, &fill);
        let thread = thread::Builder::new().name("music".into());
        if let Err(error) = thread.spawn(decode) {
            log::error!("could not start decoding music: {error}");
        }
        Self {
            rate: music.rate,
            filled,
            empty,
            chunk: Vec::new(),
            next: 0,
        }
    }

    pub fn next(&mut self) -> Next {
        if self.next == self.chunk.len() {
            match self.filled.try_recv() {
                Ok(chunk) => {
                    let used = std::mem::replace(&mut self.chunk, chunk);
                    // There is a place for every chunk, so this only fails if the
                    // decoder has reached the end.
                    let _ = self.empty.try_send(used);
                    self.next = 0;
                }
                Err(TryRecvError::Empty) => return Next::Late,
                Err(TryRecvError::Disconnected) => return Next::End,
            }
        }
        match self.chunk.get(self.next) {
            Some(frame) => {
                self.next += 1;
                Next::Frame(*frame)
            }
            None => Next::Late,
        }
    }
}

/// Fills chunks with music from the beginning to the end, over and over.
fn decode(music: &Music, empty: &Receiver<Vec<Frame>>, fill: &SyncSender<Vec<Frame>>) {
    let mut decoder = None;
    // Left over from the previous chunk, since the decoder decides how much it reads.
    let mut frames: Vec<Frame> = Vec::new();
    let mut heard_something = false;
    while let Ok(mut chunk) = empty.recv() {
        while frames.len() < CHUNK_FRAMES {
            let result = match &mut decoder {
                Some(decoder) => Decoder::read(decoder, &mut frames),
                None => Decoder::new(music.file.clone()).map(|new| {
                    decoder = Some(new);
                    true
                }),
            };
            heard_something |= !frames.is_empty();
            match result {
                Ok(true) => {}
                Ok(false) if heard_something => decoder = None,
                Ok(false) => return,
                Err(error) => {
                    log::error!("music stops: {error}");
                    return;
                }
            }
        }
        chunk.clear();
        chunk.extend(frames.drain(..CHUNK_FRAMES));
        if fill.send(chunk).is_err() {
            return;
        }
    }
}
