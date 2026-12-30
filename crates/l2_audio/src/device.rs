//! Hands the mixer to the sound device of the system.

use std::{
    fmt::Display,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::Duration,
};

use cpal::{
    ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::{Frame, mixer::Mixer};

/// A device that is playing.
pub(crate) struct Device {
    stream: cpal::Stream,
    failed: Arc<AtomicBool>,
    returned: Receiver<Box<Mixer>>,
}

/// Returns the mixer when the device no longer uses it, for whatever reason.
struct Borrowed {
    mixer: Option<Box<Mixer>>,
    back: SyncSender<Box<Mixer>>,
}

impl Drop for Borrowed {
    fn drop(&mut self) {
        if let Some(mixer) = self.mixer.take() {
            let _ = self.back.try_send(mixer);
        }
    }
}

impl Device {
    /// Opens the default device. If that fails, returns the reason and usually the
    /// mixer.
    pub fn open(mixer: Box<Mixer>) -> Result<Self, (Option<Box<Mixer>>, String)> {
        let (back, returned) = sync_channel(1);
        let failed = Arc::new(AtomicBool::new(false));
        let borrowed = Borrowed {
            mixer: Some(mixer),
            back,
        };
        match start(borrowed, failed.clone()) {
            Ok(stream) => Ok(Self {
                stream,
                failed,
                returned,
            }),
            Err(error) => Err((take_back(&returned), error)),
        }
    }

    /// Whether the device was unplugged, for example.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn close(self) -> Option<Box<Mixer>> {
        drop(self.stream);
        take_back(&self.returned)
    }
}

fn take_back(returned: &Receiver<Box<Mixer>>) -> Option<Box<Mixer>> {
    returned.recv_timeout(Duration::from_secs(1)).ok()
}

fn start(borrowed: Borrowed, failed: Arc<AtomicBool>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("there is no output device")?;
    let supported = device.default_output_config().map_err(text)?;
    let config = supported.config();
    let build = match supported.sample_format() {
        SampleFormat::I8 => build::<i8>,
        SampleFormat::I16 => build::<i16>,
        SampleFormat::I24 => build::<cpal::I24>,
        SampleFormat::I32 => build::<i32>,
        SampleFormat::U8 => build::<u8>,
        SampleFormat::U16 => build::<u16>,
        SampleFormat::U32 => build::<u32>,
        SampleFormat::F32 => build::<f32>,
        SampleFormat::F64 => build::<f64>,
        other => return Err(format!("the sample format {other} is not supported")),
    };
    let stream = build(&device, config, borrowed, failed)?;
    stream.play().map_err(text)?;
    log::info!(
        "playing sound at {} Hz on {} channels",
        config.sample_rate,
        config.channels
    );
    Ok(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    mut borrowed: Borrowed,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let channels = usize::from(config.channels).max(1);
    if let Some(mixer) = &mut borrowed.mixer {
        mixer.set_rate(config.sample_rate as f32);
    }
    let mut frames = [[0.0; 2]; 512];
    let fill = move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
        let Some(mixer) = &mut borrowed.mixer else {
            return;
        };
        for output in output.chunks_mut(frames.len() * channels) {
            let frames = &mut frames[..output.len() / channels];
            mixer.fill(frames);
            for (output, frame) in output.chunks_exact_mut(channels).zip(frames) {
                write(output, *frame);
            }
        }
    };
    let on_error = move |error: cpal::Error| match error.kind() {
        // These do not end the playback.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun => {
            log::debug!("sound device: {error}");
        }
        _ => {
            // This repeats, very quickly, until the stream is closed.
            if !failed.swap(true, Ordering::Relaxed) {
                log::warn!("the sound device failed: {error}");
            }
        }
    };
    device
        .build_output_stream(config, fill, on_error, None)
        .map_err(text)
}

/// Uses the first two speakers, or mixes everything into a single one.
fn write<T: SizedSample + FromSample<f32>>(output: &mut [T], [left, right]: Frame) {
    match output {
        [single] => *single = T::from_sample((left + right) / 2.0),
        [first, second, others @ ..] => {
            *first = T::from_sample(left);
            *second = T::from_sample(right);
            others.fill(T::from_sample(0.0));
        }
        [] => {}
    }
}

fn text(error: impl Display) -> String {
    error.to_string()
}
