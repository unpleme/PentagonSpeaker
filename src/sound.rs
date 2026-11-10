// Soft synthesized cues for the start and the end of a recording.

use std::sync::OnceLock;
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: u32 = 44_100;

// Builds a 16-bit mono WAV with two short bell-like notes.
fn cue(first_hz: f32, second_hz: f32) -> Vec<u8> {
    let total = (RATE as f32 * 0.30) as usize;
    let second_start = 0.085f32;
    let mut pcm = Vec::with_capacity(total * 2);
    for i in 0..total {
        let t = i as f32 / RATE as f32;
        let note = |hz: f32, start: f32| -> f32 {
            if t < start {
                return 0.0;
            }
            let local = t - start;
            let attack = (local / 0.006).min(1.0);
            let decay = (-local / 0.075).exp();
            let phase = std::f32::consts::TAU * hz * local;
            (phase.sin() + 0.18 * (2.0 * phase).sin()) * attack * decay
        };
        let sample = 0.16 * (note(first_hz, 0.0) + note(second_hz, second_start));
        // Short fade at the very end to avoid a click.
        let tail = ((total - i) as f32 / (RATE as f32 * 0.01)).min(1.0);
        let value = (sample * tail).clamp(-1.0, 1.0);
        pcm.extend_from_slice(&((value * i16::MAX as f32) as i16).to_le_bytes());
    }

    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

fn play(wav: &'static [u8]) {
    // The buffer is static, as required for asynchronous playback from memory.
    unsafe {
        PlaySoundW(
            wav.as_ptr() as *const u16,
            std::ptr::null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

pub fn start() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    play(WAV.get_or_init(|| cue(587.33, 880.0)));
}

pub fn stop() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    play(WAV.get_or_init(|| cue(783.99, 523.25)));
}
