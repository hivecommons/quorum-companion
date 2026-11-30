//! Platform-independent WAV validation and render format conversion.

use quorum_capture_common::{parse_play_wav, PLAY_RATE};

use crate::pcm::{Format, Resampler, SampleKind};

pub fn virtual_hint(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("vb-audio") || name.contains("cable input") || name.contains("virtual")
}

/// The play WAV's samples in [-1, 1], by the shared rule in
/// `quorum_capture_common::parse_play_wav`. The error is the one-line reason for stderr.
pub fn parse_wav(bytes: &[u8]) -> Result<Vec<f32>, String> {
    Ok(parse_play_wav(bytes)?
        .into_iter()
        .map(|s| f32::from(s) / 32_768.0)
        .collect())
}

pub fn convert(samples: &[f32], format: Format, valid_bits: u16) -> Vec<u8> {
    if samples.is_empty() {
        return Vec::new();
    }
    let frames = ((samples.len() as u64 * u64::from(format.rate) + u64::from(PLAY_RATE) - 1)
        / u64::from(PLAY_RATE)) as usize;
    let mut resampler = Resampler::new(PLAY_RATE, format.rate);
    let mut mono = resampler.push(samples);
    while mono.len() < frames {
        mono.extend(resampler.push(&[*samples.last().unwrap()]));
    }
    mono.truncate(frames);
    let mut out = Vec::with_capacity(frames * format.frame_bytes());
    for sample in mono {
        let value = sample.clamp(-1.0, 1.0);
        for _ in 0..format.channels {
            match format.kind {
                SampleKind::I16 => {
                    let sample = (value * 32_768.0).clamp(-32_768.0, 32_767.0) as i16;
                    out.extend_from_slice(&(sample & (!0i16 << (16 - valid_bits))).to_le_bytes());
                }
                SampleKind::I32 => {
                    let sample = (f64::from(value) * 2_147_483_648.0)
                        .clamp(-2_147_483_648.0, 2_147_483_647.0)
                        as i32;
                    out.extend_from_slice(&(sample & (!0i32 << (32 - valid_bits))).to_le_bytes());
                }
                SampleKind::F32 => out.extend_from_slice(&value.to_le_bytes()),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let mut b = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x04\0\0\0".to_vec();
        b.extend_from_slice(&[0, 128, 255, 127]);
        b
    }

    #[test]
    fn parses_to_unit_range_samples() {
        // The WAV cases live with `parse_play_wav` in capture/common; this only checks the
        // wiring and the i16 to f32 mapping.
        let b = wav();
        assert_eq!(parse_wav(&b).unwrap(), [-1.0, 32767.0 / 32768.0]);
        assert!(parse_wav(&b[..20]).is_err());
    }

    #[test]
    fn converts_rate_channels_and_sample_types_without_losing_tail() {
        let f = Format {
            kind: SampleKind::F32,
            channels: 2,
            rate: 48_000,
        };
        let bytes = convert(&[0.5, -0.5], f, 32);
        let values: Vec<_> = bytes
            .chunks_exact(4)
            .map(|s| f32::from_le_bytes(s.try_into().unwrap()))
            .collect();
        assert_eq!(values, [0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5]);
        let f = Format {
            kind: SampleKind::I16,
            channels: 1,
            rate: 16_000,
        };
        let bytes = convert(&[-1.0], f, 16);
        assert_eq!(bytes, i16::MIN.to_le_bytes());
        let f = Format {
            kind: SampleKind::I32,
            ..f
        };
        assert_eq!(convert(&[-1.0], f, 32), i32::MIN.to_le_bytes());
        assert_eq!(convert(&[0.12345], f, 24)[0], 0);
        assert!(convert(&[], f, 32).is_empty());
    }

    #[test]
    fn recognizes_virtual_device_names() {
        assert!(virtual_hint("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(virtual_hint("VB-Audio Hi-Fi Cable"));
        assert!(virtual_hint("Virtual Speaker"));
        assert!(!virtual_hint("Realtek Speakers"));
    }
}
