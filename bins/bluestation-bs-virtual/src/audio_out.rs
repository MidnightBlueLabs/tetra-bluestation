//! Sound card output through cpal: plays the mixer out on the configured device.

use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::config::AudioConfig;
use crate::mixer::{Mixer, Resampler};

/// Open the output device and start playing the mixer. The returned stream plays as long as it
/// is kept alive.
pub fn start(cfg: &AudioConfig, mixer: Arc<Mutex<Mixer>>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = match cfg.output_device.as_deref() {
        None => host.default_output_device().ok_or("no default output device")?,
        Some(want) => {
            let devices: Vec<cpal::Device> = host
                .output_devices()
                .map_err(|e| format!("cannot list output devices: {e}"))?
                .collect();
            let wanted = want.to_lowercase();
            let names: Vec<String> = devices.iter().map(|d| d.to_string()).collect();
            let index = names.iter().position(|n| n.to_lowercase().contains(&wanted)).ok_or_else(|| {
                let mut available = names.clone();
                available.sort();
                available.dedup();
                format!("no output device matches '{want}'; available: {available:?}")
            })?;
            devices.into_iter().nth(index).expect("index from the same list")
        }
    };
    let supported = device
        .default_output_config()
        .map_err(|e| format!("output device '{device}' has no usable configuration: {e}"))?;
    let config = supported.config();
    let (channels, rate) = (config.channels as usize, config.sample_rate);

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, channels, rate, mixer),
        SampleFormat::I16 => build::<i16>(&device, &config, channels, rate, mixer),
        SampleFormat::I32 => build::<i32>(&device, &config, channels, rate, mixer),
        SampleFormat::U16 => build::<u16>(&device, &config, channels, rate, mixer),
        SampleFormat::U8 => build::<u8>(&device, &config, channels, rate, mixer),
        other => return Err(format!("unsupported output sample format {other:?}")),
    }
    .map_err(|e| format!("cannot open output stream on '{device}': {e}"))?;
    stream.play().map_err(|e| format!("cannot start output stream: {e}"))?;
    tracing::info!("voice playback on '{}' ({} Hz, {} channel(s))", device, rate, channels);
    Ok(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    rate: u32,
    mixer: Arc<Mutex<Mixer>>,
) -> Result<cpal::Stream, cpal::Error> {
    let mut resampler = Resampler::new(rate);
    device.build_output_stream::<T, _, _>(
        config.clone(),
        move |data: &mut [T], _| {
            let mut mixer = mixer.lock().unwrap_or_else(|e| e.into_inner());
            for frame in data.chunks_mut(channels) {
                let sample = T::from_sample(resampler.next(|| mixer.next_sample()) / 32768.0);
                frame.fill(sample);
            }
        },
        |e| tracing::warn!("voice playback: output stream error: {e}"),
        None,
    )
}
