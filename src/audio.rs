use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
// `Sample` provides `from_sample` used in the stream callback.
use std::sync::{Arc, Mutex};

pub const TARGET_RATE: u32 = 16_000;
// Hard cap so a forgotten toggle recording cannot eat all memory.
const MAX_SECONDS: usize = 15 * 60;

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_owned())
}

pub fn input_device_names() -> Vec<String> {
    let host = cpal::default_host();
    match host.input_devices() {
        Ok(devices) => devices.filter_map(|d| device_name(&d)).collect(),
        Err(_) => Vec::new(),
    }
}

fn pick_device(wanted: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(name) = wanted {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(found) = devices.find(|d| device_name(d).as_deref() == Some(name)) {
                return Ok(found);
            }
        }
    }
    host.default_input_device()
        .ok_or_else(|| crate::i18n::tr("микрофон не найден", "no microphone found").to_owned())
}

pub struct Recorder {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    samples: Arc<Mutex<Vec<f32>>>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let limit = config.sample_rate as usize * MAX_SECONDS;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mut buf = match samples.lock() {
                    Ok(b) => b,
                    Err(_) => return,
                };
                if buf.len() >= limit {
                    return;
                }
                // Downmix interleaved frames to mono.
                let mut energy = 0.0f32;
                let mut frames = 0usize;
                for frame in data.chunks(channels.max(1)) {
                    let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                    let mono = sum / frame.len() as f32;
                    energy += mono * mono;
                    frames += 1;
                    buf.push(mono);
                }
                if frames > 0 {
                    // RMS level for the on-screen indicator.
                    crate::overlay::set_level((energy / frames as f32).sqrt());
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| e.to_string())
}

impl Recorder {
    pub fn start(wanted: Option<&str>) -> Result<Self, String> {
        let device = pick_device(wanted)?;
        let supported = device.default_input_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let rate = config.sample_rate;
        let samples = Arc::new(Mutex::new(Vec::<f32>::with_capacity(rate as usize * 30)));

        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, samples.clone())?,
            SampleFormat::I16 => build::<i16>(&device, config, samples.clone())?,
            SampleFormat::I32 => build::<i32>(&device, config, samples.clone())?,
            SampleFormat::U16 => build::<u16>(&device, config, samples.clone())?,
            SampleFormat::I8 => build::<i8>(&device, config, samples.clone())?,
            other => return Err(format!("неподдерживаемый формат звука: {other}")),
        };
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self {
            stream,
            samples,
            rate,
        })
    }

    // Stops the stream and returns mono samples resampled to 16 kHz.
    pub fn finish(self) -> Vec<f32> {
        drop(self.stream);
        let raw = match self.samples.lock() {
            Ok(mut b) => std::mem::take(&mut *b),
            Err(_) => Vec::new(),
        };
        resample(&raw, self.rate, TARGET_RATE)
    }
}

// Windowed-sinc resampler. Handles arbitrary rate pairs and low-passes
// below the lower Nyquist frequency to avoid aliasing when downsampling.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let cutoff = ratio.min(1.0);
    let half = (16.0 / cutoff).ceil() as isize;
    let out_len = (input.len() as f64 * ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    let last = input.len() as isize - 1;

    for i in 0..out_len {
        let pos = i as f64 / ratio;
        let center = pos.floor() as isize;
        let mut acc = 0.0f64;
        for j in (center - half + 1)..=(center + half) {
            if j < 0 || j > last {
                continue;
            }
            let x = pos - j as f64;
            let sx = std::f64::consts::PI * x * cutoff;
            let sinc = if sx.abs() < 1e-9 { 1.0 } else { sx.sin() / sx };
            let wx = x / half as f64;
            let window = 0.5 + 0.5 * (std::f64::consts::PI * wx).cos();
            acc += input[j as usize] as f64 * sinc * cutoff * window;
        }
        out.push(acc as f32);
    }
    out
}
