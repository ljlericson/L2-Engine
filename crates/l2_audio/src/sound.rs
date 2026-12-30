use std::{
    fmt,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use crate::{
    Frame,
    decode::{DecodeError, Decoder},
};

/// A short sound, ready to be played any number of times. Cloning it is cheap.
///
/// It is kept in memory uncompressed, which takes about 0.4 MB per second. Use
/// [`Music`] for long recordings.
#[derive(Clone)]
pub struct Sound {
    /// Shared by all clones, so that all of them can be changed at once.
    slot: Arc<RwLock<Slot>>,
}

struct Slot {
    data: Arc<SoundData>,
    revision: u64,
}

pub(crate) struct SoundData {
    pub frames: Vec<Frame>,
    /// Frames per second.
    pub rate: u32,
}

impl Sound {
    /// Reads the contents of a WAV, Ogg Vorbis, FLAC or MP3 file.
    pub fn decode(file: Vec<u8>) -> Result<Self, DecodeError> {
        let mut decoder = Decoder::new(file.into())?;
        let mut frames = Vec::new();
        while decoder.read(&mut frames)? {}
        frames.shrink_to_fit();
        Ok(Self::from_frames(frames, decoder.rate()))
    }

    /// Uses pairs of a left and a right sample between -1 and 1. The rate is the
    /// number of pairs per second.
    ///
    /// # Panics
    ///
    /// If the rate is zero.
    pub fn from_frames(frames: Vec<[f32; 2]>, rate: u32) -> Self {
        assert_ne!(rate, 0, "the sample rate must not be zero");
        Self {
            slot: Arc::new(RwLock::new(Slot {
                data: Arc::new(SoundData { frames, rate }),
                revision: 0,
            })),
        }
    }

    /// Makes this sound and all its clones sound like `other` from now on. What is
    /// already playing is not affected.
    pub fn replace(&self, other: &Self) {
        let data = other.data();
        let mut slot = self.slot.write().unwrap_or_else(PoisonError::into_inner);
        slot.data = data;
        slot.revision += 1;
    }

    /// How often the sound was [replaced](Self::replace).
    pub fn revision(&self) -> u64 {
        let slot = self.slot.read().unwrap_or_else(PoisonError::into_inner);
        slot.revision
    }

    pub(crate) fn data(&self) -> Arc<SoundData> {
        let slot = self.slot.read().unwrap_or_else(PoisonError::into_inner);
        slot.data.clone()
    }

    pub fn duration(&self) -> Duration {
        let data = self.data();
        Duration::from_secs_f64(data.frames.len() as f64 / f64::from(data.rate))
    }

    /// Whether both are clones of the same sound.
    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.slot, &other.slot)
    }
}

impl fmt::Debug for Sound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sound")
            .field("duration", &self.duration())
            .finish_non_exhaustive()
    }
}

/// A long recording that is decoded while it plays. Cloning it is cheap.
#[derive(Clone)]
pub struct Music {
    pub(crate) file: Arc<[u8]>,
    pub(crate) rate: u32,
}

impl Music {
    /// Uses the contents of an Ogg Vorbis, FLAC, MP3 or WAV file.
    ///
    /// Prefer Ogg Vorbis or FLAC. MP3 files begin and end with a short silence,
    /// which is audible when the music repeats.
    pub fn decode(file: Vec<u8>) -> Result<Self, DecodeError> {
        let file: Arc<[u8]> = file.into();
        let rate = Decoder::new(file.clone())?.rate();
        Ok(Self { file, rate })
    }
}

impl fmt::Debug for Music {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Music")
            .field("rate", &self.rate)
            .finish_non_exhaustive()
    }
}
