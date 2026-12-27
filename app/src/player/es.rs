//! Frames as Windows' and Linux's decoders take them: H.264 with start codes,
//! AAC with ADTS headers.

use crate::demux::{AudioFormat, Frame, VideoFormat};

/// What the decoder needs to know before the first frame.
#[derive(Clone)]
pub enum Format {
    /// The parameter sets, each after a start code.
    Video(Vec<u8>),
    Audio { sample_rate: u32, channels: u16 },
}

const START_CODE: [u8; 4] = [0, 0, 0, 1];

impl Format {
    pub fn video(f: &VideoFormat) -> Option<Self> {
        (!f.sps.is_empty() && !f.pps.is_empty()).then(|| Self::Video([&START_CODE[..], &f.sps, &START_CODE, &f.pps].concat()))
    }

    pub fn audio(f: &AudioFormat) -> Option<Self> {
        rate_index(f.sample_rate)?;
        Some(Self::Audio { sample_rate: f.sample_rate, channels: f.channels })
    }
}

/// Our frames hold length-prefixed NAL units; the decoder wants start codes,
/// and the parameter sets before each key frame.
pub fn annex_b(frame: &Frame, sets: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.data.len() + sets.len());
    if frame.sync {
        out.extend_from_slice(sets);
    }
    let mut rest = frame.data.as_slice();
    while let Some((len, tail)) = rest.split_first_chunk::<4>() {
        let len = u32::from_be_bytes(*len) as usize;
        let Some((nal, after)) = tail.split_at_checked(len) else { break };
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(nal);
        rest = after;
    }
    out
}

fn rate_index(sample_rate: u32) -> Option<u8> {
    const RATES: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];
    RATES.iter().position(|r| *r == sample_rate).and_then(|i| u8::try_from(i).ok())
}

#[cfg(not(target_os = "android"))]
/// An AAC-LC frame behind the ADTS header that says what it is.
pub fn adts(data: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let rate = rate_index(sample_rate).unwrap_or(3);
    let channels = channels.to_le_bytes()[0] & 7;
    let len = u32::try_from(data.len() + 7).unwrap_or(0) & 0x1fff;
    let [_, _, high, low] = len.to_be_bytes();
    let mut out = Vec::with_capacity(data.len() + 7);
    out.extend_from_slice(&[
        0xff,
        0xf1,
        (1 << 6) | (rate << 2) | (channels >> 2),
        ((channels & 3) << 6) | (high >> 3),
        (high << 5) | (low >> 3),
        (low << 5) | 0x1f,
        0xfc,
    ]);
    out.extend_from_slice(data);
    out
}

/// What an AAC-LC decoder needs to know of raw frames (`AudioSpecificConfig`).
#[cfg(target_os = "android")]
pub fn specific_config(sample_rate: u32, channels: u16) -> [u8; 2] {
    let rate = rate_index(sample_rate).unwrap_or(3);
    let channels = channels.to_le_bytes()[0] & 0x0f;
    [(2 << 3) | (rate >> 1), ((rate & 1) << 7) | (channels << 3)]
}
