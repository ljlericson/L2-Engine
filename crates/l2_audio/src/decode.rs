//! Reads sound files.

use std::{fmt::Display, io::Cursor, sync::Arc};

use symphonia::core::{
    codecs::audio::AudioDecoder,
    errors::Error,
    formats::{FormatReader, TrackType},
    io::MediaSourceStream,
};

use crate::Frame;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("could not decode the sound: {0}")]
pub struct DecodeError(String);

impl DecodeError {
    fn new(reason: impl Display) -> Self {
        Self(reason.to_string())
    }
}

/// Decodes a file piece by piece.
pub(crate) struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    rate: u32,
    samples: Vec<f32>,
}

impl Decoder {
    pub fn new(data: Arc<[u8]>) -> Result<Self, DecodeError> {
        let source = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
        let format = symphonia::default::get_probe()
            .probe(
                &Default::default(),
                source,
                Default::default(),
                Default::default(),
            )
            .map_err(DecodeError::new)?;
        let missing = || DecodeError::new("the file contains no sound");
        let track = format.default_track(TrackType::Audio).ok_or_else(missing)?;
        let parameters = track.codec_params.as_ref().and_then(|codec| codec.audio());
        let parameters = parameters.ok_or_else(missing)?;
        let rate = parameters.sample_rate.filter(|rate| *rate > 0);
        let rate = rate.ok_or_else(|| DecodeError::new("the sample rate is unknown"))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(parameters, &Default::default())
            .map_err(DecodeError::new)?;
        Ok(Self {
            track: track.id,
            rate,
            decoder,
            format,
            samples: Vec::new(),
        })
    }

    /// Frames per second.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Appends the next few frames. Returns false at the end.
    pub fn read(&mut self, frames: &mut Vec<Frame>) -> Result<bool, DecodeError> {
        let packet = loop {
            match self.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track => break packet,
                Ok(Some(_)) => {}
                Ok(None) | Err(Error::ResetRequired) => return Ok(false),
                Err(error) => return Err(DecodeError::new(error)),
            }
        };
        let buffer = match self.decoder.decode(&packet) {
            Ok(buffer) => buffer,
            // Damaged pieces are skipped, as in other players.
            Err(Error::DecodeError(_) | Error::IoError(_)) => return Ok(true),
            Err(error) => return Err(DecodeError::new(error)),
        };
        let channels = buffer.num_planes().max(1);
        self.samples.clear();
        self.samples.resize(buffer.samples_interleaved(), 0.0);
        buffer.copy_to_slice_interleaved(&mut self.samples);
        // Any channels beyond stereo are left out.
        let second = 1.min(channels - 1);
        let read = self.samples.chunks_exact(channels);
        frames.extend(read.map(|samples| [samples[0], samples[second]]));
        Ok(true)
    }
}
