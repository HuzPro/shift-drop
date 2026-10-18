//! The soft tick when a petal lights up, synthesised once and played from memory.

use std::sync::OnceLock;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const RATE: u32 = 44_100;

fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// A 28 ms glassy tick: two detuned partials with a fast attack and exponential decay.
fn tick() -> Vec<u8> {
    let n = (RATE as f32 * 0.028) as usize;
    let samples: Vec<i16> = (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let env = (1.0 - (-t * 900.0).exp()) * (-t * 160.0).exp();
            let s = (t * 2_900.0 * std::f32::consts::TAU).sin() * 0.6 + (t * 4_350.0 * std::f32::consts::TAU).sin() * 0.25;
            (s * env * 0.16 * i16::MAX as f32) as i16
        })
        .collect();
    wav(&samples)
}

pub fn play_tick() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    let w = WAV.get_or_init(tick);
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}
