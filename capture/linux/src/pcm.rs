//! PCM conversion to what hive and Quorum take (16 kHz mono s16le) and the helper's stdout
//! frames. Plain logic, tested on every platform.
//!
//! The recorders (`pw-record`, or `parec` on pipewire-pulse) hand the helper interleaved s16le
//! at 48 kHz, the usual PipeWire graph rate, so PipeWire does no extra resampling of its own.
//! The helper downmixes to mono, resamples to 16 kHz and writes each read as one frame.

pub use quorum_capture_common::{to_s16le, Resampler, CHANNEL_CALL, CHANNEL_MIC, TARGET_RATE};

const SAMPLE_BYTES: usize = 2;

/// The only WAV `play` accepts: what Quorum sends in `speech.audio`.
pub const PLAY_RATE: u32 = 24_000;
const WAV_FORMAT_PCM: u16 = 1;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Checks that `bytes` is a WAV file `play` may hand to the player: RIFF/WAVE, a `fmt ` chunk
/// of PCM, 16-bit, mono, 24 kHz, then a non-empty `data` chunk. Any other chunk (`LIST`, ...)
/// is skipped. The error is the one-line reason for stderr.
pub fn check_wav(bytes: &[u8]) -> Result<(), String> {
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(&b"WAVE"[..]) {
        return Err("not a RIFF/WAVE file".to_string());
    }
    let mut at: usize = 12;
    let mut format_ok = false;
    while at.saturating_add(8) <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(bytes, at + 4).unwrap_or(0);
        let body = at + 8;
        match id {
            b"fmt " => {
                let field = |offset: usize| u16_at(bytes, body + offset);
                let header = (field(0), field(2), u32_at(bytes, body + 4), field(14));
                let (Some(format), Some(channels), Some(rate), Some(bits)) = header else {
                    return Err("truncated fmt chunk".to_string());
                };
                if format != WAV_FORMAT_PCM {
                    return Err(format!("WAV format {format} is not PCM"));
                }
                if channels != 1 || rate != PLAY_RATE || bits != 16 {
                    return Err(format!(
                        "WAV is {channels} channel(s), {rate} Hz, {bits}-bit; \
                         expected mono, {PLAY_RATE} Hz, 16-bit"
                    ));
                }
                format_ok = true;
            }
            b"data" => {
                if !format_ok {
                    return Err("WAV data chunk before its fmt chunk".to_string());
                }
                // Streamed WAVs may leave the size unset (0 or 0xFFFFFFFF): count what is
                // actually there.
                if bytes.len() < body + SAMPLE_BYTES {
                    return Err("WAV has no audio samples".to_string());
                }
                return Ok(());
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        at = body.saturating_add(size).saturating_add(size % 2);
    }
    if format_ok {
        Err("WAV has no data chunk".to_string())
    } else {
        Err("WAV has no fmt chunk".to_string())
    }
}

/// Downmixes interleaved s16le to mono samples in [-1, 1] by averaging the channels. A trailing
/// partial frame is ignored.
pub fn to_mono(bytes: &[u8], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    bytes
        .chunks_exact(SAMPLE_BYTES * channels)
        .map(|frame| {
            let sum: f32 = frame
                .chunks_exact(SAMPLE_BYTES)
                .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0)
                .sum();
            sum / channels as f32
        })
        .collect()
}

/// Turns a recorder's raw s16le stream (read in arbitrary pieces) into 16 kHz mono s16le. A
/// piece that ends inside a frame keeps the rest for the next one.
pub struct Converter {
    channels: usize,
    leftover: Vec<u8>,
    resampler: Resampler,
}

impl Converter {
    pub fn new(rate: u32, channels: u16) -> Converter {
        Converter {
            channels: usize::from(channels.max(1)),
            leftover: Vec::new(),
            resampler: Resampler::new(rate, TARGET_RATE),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.leftover.extend_from_slice(bytes);
        let frame_bytes = SAMPLE_BYTES * self.channels;
        let whole = self.leftover.len() - self.leftover.len() % frame_bytes;
        let mono = to_mono(&self.leftover[..whole], self.channels);
        self.leftover.drain(..whole);
        to_s16le(&self.resampler.push(&mono))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV header with the given format fields, an optional extra chunk before the data, and
    /// `n` 16-bit samples of silence.
    fn wav(format: u16, channels: u16, rate: u32, bits: u16, extra: bool, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        if extra {
            out.extend_from_slice(b"LIST");
            out.extend_from_slice(&3u32.to_le_bytes());
            out.extend_from_slice(&[1, 2, 3, 0]); // odd size, one pad byte
        }
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        let block = channels * bits / 8;
        out.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&((n * 2) as u32).to_le_bytes());
        out.resize(out.len() + n * 2, 0);
        out
    }

    #[test]
    fn quorum_speech_wav_is_accepted() {
        let plain = wav(1, 1, PLAY_RATE, 16, false, 240);
        assert_eq!(check_wav(&plain), Ok(()));
        let with_list = wav(1, 1, PLAY_RATE, 16, true, 240);
        assert_eq!(check_wav(&with_list), Ok(()));
    }

    fn reason(bytes: &[u8]) -> String {
        check_wav(bytes).unwrap_err()
    }

    #[test]
    fn other_wavs_are_refused_with_a_reason() {
        assert!(check_wav(b"").is_err());
        assert!(check_wav(b"OggS\0\0\0\0WAVE").is_err());
        let float = wav(3, 1, PLAY_RATE, 32, false, 240);
        assert!(reason(&float).contains("not PCM"));
        let stereo = wav(1, 2, PLAY_RATE, 16, false, 240);
        assert!(reason(&stereo).contains("expected mono"));
        let rate_16k = wav(1, 1, 16_000, 16, false, 240);
        assert!(reason(&rate_16k).contains("16000 Hz"));
        let eight_bit = wav(1, 1, PLAY_RATE, 8, false, 240);
        assert!(reason(&eight_bit).contains("8-bit"));
        let empty = wav(1, 1, PLAY_RATE, 16, false, 0);
        assert!(reason(&empty).contains("no audio"));
        let full = wav(1, 1, PLAY_RATE, 16, false, 240);
        // Cut inside the fmt chunk, and before the data chunk.
        assert!(reason(&full[..20]).contains("truncated"));
        assert!(reason(&full[..36]).contains("no data chunk"));
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    fn s16(values: &[i16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    #[test]
    fn stereo_downmixes_to_the_mean() {
        let mut bytes = s16(&[16_384, 0, -32_768, -32_768, 100, -100]);
        bytes.push(7); // a partial frame is ignored
        assert!(close(&to_mono(&bytes, 2), &[0.25, -1.0, 0.0]));
        assert!(close(&to_mono(&s16(&[16_384]), 1), &[0.5]));
        assert!(close(&to_mono(&s16(&[16_384]), 0), &[0.5]));
    }

    #[test]
    fn converter_gives_16k_mono_whatever_the_read_sizes() {
        // 30 ms of 48 kHz stereo: 1440 frames of 4 bytes.
        let values: Vec<i16> = (0..2_880)
            .map(|i| ((i * 37) % 2_000) as i16 - 1_000)
            .collect();
        let raw = s16(&values);
        let mut whole = Converter::new(48_000, 2);
        let a = whole.push(&raw);
        let mut pieces = Converter::new(48_000, 2);
        let mut b = Vec::new();
        // Odd piece sizes split samples and frames.
        for piece in raw.chunks(13) {
            b.extend(pieces.push(piece));
        }
        assert_eq!(a.len(), 480 * 2);
        assert_eq!(a, b);
    }

    #[test]
    fn converter_keeps_a_partial_frame_for_the_next_read() {
        let mut c = Converter::new(TARGET_RATE, 2);
        let raw = s16(&[1_000, 3_000, -2_000, -2_000]);
        assert!(c.push(&raw[..3]).is_empty());
        let out = c.push(&raw[3..]);
        assert_eq!(samples(&out).len(), 2);
        assert!((samples(&out)[0] - 2_000).abs() <= 1);
        assert!((samples(&out)[1] + 2_000).abs() <= 1);
    }
}
