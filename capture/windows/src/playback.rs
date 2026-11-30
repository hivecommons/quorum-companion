//! Platform-independent WAV validation and render format conversion.

use crate::pcm::{Format, Resampler, SampleKind};

const RATE: u32 = 24_000;

pub fn virtual_hint(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("vb-audio") || name.contains("cable input") || name.contains("virtual")
}

pub fn parse_wav(bytes: &[u8]) -> Result<Vec<f32>, &'static str> {
    fn u16_at(b: &[u8], i: usize) -> u16 {
        u16::from_le_bytes([b[i], b[i + 1]])
    }
    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
    }
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("invalid WAV header");
    }
    let end = (u32_at(bytes, 4) as usize)
        .checked_add(8)
        .ok_or("invalid WAV length")?;
    if end != bytes.len() {
        return Err("invalid WAV length");
    }
    let mut pos = 12usize;
    let mut format = false;
    let mut data = None;
    while pos < end {
        if end - pos < 8 {
            return Err("truncated WAV chunk");
        }
        let size = u32_at(bytes, pos + 4) as usize;
        let start = pos + 8;
        let next = start.checked_add(size).ok_or("invalid WAV chunk")?;
        let padded = next.checked_add(size & 1).ok_or("invalid WAV chunk")?;
        if padded > end {
            return Err("truncated WAV chunk");
        }
        match &bytes[pos..pos + 4] {
            b"fmt " => {
                if format
                    || size < 16
                    || u16_at(bytes, start) != 1
                    || u16_at(bytes, start + 2) != 1
                    || u32_at(bytes, start + 4) != RATE
                    || u32_at(bytes, start + 8) != RATE * 2
                    || u16_at(bytes, start + 12) != 2
                    || u16_at(bytes, start + 14) != 16
                {
                    return Err("WAV must be 24 kHz mono 16-bit PCM");
                }
                format = true;
            }
            b"data" => {
                if data.is_some() || size % 2 != 0 {
                    return Err("invalid WAV data");
                }
                data = Some(&bytes[start..next]);
            }
            _ => {}
        }
        pos = padded;
    }
    let data = data.ok_or("missing WAV data")?;
    if !format {
        return Err("missing WAV format");
    }
    Ok(data
        .chunks_exact(2)
        .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0)
        .collect())
}

pub fn convert(samples: &[f32], format: Format, valid_bits: u16) -> Vec<u8> {
    if samples.is_empty() {
        return Vec::new();
    }
    let frames = ((samples.len() as u64 * u64::from(format.rate) + u64::from(RATE) - 1)
        / u64::from(RATE)) as usize;
    let mut resampler = Resampler::new(RATE, format.rate);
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
    fn parses_and_validates_riff_chunks() {
        let b = wav();
        assert_eq!(parse_wav(&b).unwrap(), [-1.0, 32767.0 / 32768.0]);
        for n in 0..b.len() {
            assert!(parse_wav(&b[..n]).is_err());
        }
        let mut bad = b.clone();
        bad[22] = 2;
        assert!(parse_wav(&bad).is_err());
        bad = b.clone();
        bad[40] = 3;
        assert!(parse_wav(&bad).is_err());
        let mut extra = b.clone();
        extra.splice(12..12, *b"JUNK\x01\0\0\0x\0");
        extra[4..8].copy_from_slice(&50u32.to_le_bytes());
        assert_eq!(parse_wav(&extra).unwrap(), parse_wav(&b).unwrap());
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
