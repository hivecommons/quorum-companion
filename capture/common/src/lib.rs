//! The wire contract between the capture helpers and the Tauri host (`src-tauri/src/audio.rs`):
//! the 16 kHz target rate, the channel bytes, s16le encoding, the resampler and the stdout
//! frame layout, and the WAV that `play <device>` reads from stdin. Platform-neutral, shared by
//! the Linux and Windows helpers and by the host's frame reader so they cannot drift; the macOS
//! helper's `parseWAV` follows `parse_play_wav`. The `detect` mode's state machines live here
//! too ([`detect`]), so call detection cannot drift between the two Rust helpers, and so do the
//! JSON lines `detect` prints and the `list` entry shape ([`detect::DetectLine`], [`list`]).

pub mod detect;
pub mod list;
pub mod stdio;

/// The sample rate the companion streams.
pub const TARGET_RATE: u32 = 16_000;
/// Frame channel byte for the meeting app's audio.
pub const CHANNEL_CALL: u8 = 0;
/// Frame channel byte for the microphone.
pub const CHANNEL_MIC: u8 = 1;

/// The only WAV rate `play` accepts: what Quorum sends in `speech.audio`.
pub const PLAY_RATE: u32 = 24_000;
const WAV_FORMAT_PCM: u16 = 1;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// Parses the WAV `play` reads from stdin and returns its samples: RIFF/WAVE, a `fmt ` chunk of
/// PCM, 16-bit, mono, 24 kHz, then a non-empty `data` chunk. Any other chunk (`LIST`, ...) is
/// skipped and the RIFF size is not checked. A data chunk whose size is unset (0 or 0xFFFFFFFF)
/// or runs past the end (a streamed WAV) is read to the end of the input; an odd trailing byte
/// is dropped. The error is the one-line reason for stderr.
pub fn parse_play_wav(bytes: &[u8]) -> Result<Vec<i16>, String> {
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
                if size < 16 {
                    return Err("truncated fmt chunk".to_string());
                }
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
                // Streamed WAVs may leave the size unset (0 or 0xFFFFFFFF): read what is
                // actually there.
                let unset = size == 0 || size == u32::MAX;
                let size = usize::try_from(size).unwrap_or(usize::MAX);
                let end = if unset {
                    bytes.len()
                } else {
                    body.saturating_add(size).min(bytes.len())
                };
                let samples: Vec<i16> = bytes[body..end]
                    .chunks_exact(2)
                    .map(|s| i16::from_le_bytes([s[0], s[1]]))
                    .collect();
                if samples.is_empty() {
                    return Err("WAV has no audio samples".to_string());
                }
                return Ok(samples);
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

/// Mono samples to s16le bytes, clamping to the 16-bit range.
pub fn to_s16le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let s = if s.is_nan() { 0.0 } else { s.clamp(-1.0, 1.0) };
        let v = (s * 32_767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// A streaming resampler that averages the input over each output sample's span (an area or
/// box filter). Going down from 48 or 44.1 kHz to 16 kHz this is a simple anti-alias filter,
/// enough for speech recognition; 48 to 16 kHz is the plain mean of every three samples.
/// State carries over between buffers, so splitting the input anywhere gives the same output.
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Where the next output sample starts, in `pending` sample units.
    pos: f64,
    pending: Vec<f32>,
}

impl Resampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Resampler {
        Resampler {
            step: f64::from(from_rate.max(1)) / f64::from(to_rate.max(1)),
            pos: 0.0,
            pending: Vec::new(),
        }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(input);
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 1);
        loop {
            let start = self.pos;
            let end = start + self.step;
            if end.ceil() as usize > self.pending.len() {
                break;
            }
            out.push((self.area(start, end) / self.step) as f32);
            self.pos = end;
        }
        let consumed = (self.pos.floor() as usize).min(self.pending.len());
        self.pending.drain(..consumed);
        self.pos -= consumed as f64;
        out
    }

    /// The integral of the step function `pending[i]` on `[i, i + 1)` over `[start, end)`.
    fn area(&self, start: f64, end: f64) -> f64 {
        let first = start.floor() as usize;
        let last = (end.ceil() as usize).min(self.pending.len());
        let mut total = 0.0;
        for (i, value) in self.pending[first..last].iter().enumerate() {
            let lo = (first + i) as f64;
            let overlap = end.min(lo + 1.0) - start.max(lo);
            if overlap > 0.0 {
                total += f64::from(*value) * overlap;
            }
        }
        total
    }
}

/// One helper frame: channel byte, little-endian u32 length, PCM (src-tauri/src/audio.rs).
pub fn frame(channel: u8, pcm: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + pcm.len());
    out.push(channel);
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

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

    /// What Quorum's `encodeWav` writes: exact RIFF and data sizes, two samples.
    fn quorum_wav() -> Vec<u8> {
        let mut b = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x04\0\0\0".to_vec();
        b.extend_from_slice(&[0, 128, 255, 127]);
        b
    }

    fn reason(bytes: &[u8]) -> String {
        parse_play_wav(bytes).unwrap_err()
    }

    #[test]
    fn quorum_speech_wav_is_accepted() {
        let plain = wav(1, 1, PLAY_RATE, 16, false, 240);
        assert_eq!(parse_play_wav(&plain), Ok(vec![0; 240]));
        let with_list = wav(1, 1, PLAY_RATE, 16, true, 240);
        assert_eq!(parse_play_wav(&with_list), Ok(vec![0; 240]));
        assert_eq!(parse_play_wav(&quorum_wav()), Ok(vec![i16::MIN, i16::MAX]));
    }

    #[test]
    fn other_wavs_are_refused_with_a_reason() {
        assert!(parse_play_wav(b"").is_err());
        assert!(parse_play_wav(b"OggS\0\0\0\0WAVE").is_err());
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
        let mut data_first = quorum_wav();
        data_first[12..16].copy_from_slice(b"data");
        data_first[36..40].copy_from_slice(b"fmt ");
        assert!(reason(&data_first).contains("before its fmt"));
    }

    #[test]
    fn truncated_input_keeps_only_whole_samples() {
        let b = quorum_wav();
        // Up to the first whole sample nothing plays; after it the data reads to the end.
        for n in 0..46 {
            assert!(parse_play_wav(&b[..n]).is_err(), "{n} bytes");
        }
        assert_eq!(parse_play_wav(&b[..46]), Ok(vec![i16::MIN]));
        assert_eq!(parse_play_wav(&b[..47]), Ok(vec![i16::MIN]));
    }

    #[test]
    fn odd_data_size_drops_the_trailing_byte() {
        let mut odd = quorum_wav();
        odd[40] = 3;
        assert_eq!(parse_play_wav(&odd), Ok(vec![i16::MIN]));
    }

    #[test]
    fn riff_size_is_not_checked() {
        let mut extra = quorum_wav();
        extra.splice(12..12, *b"JUNK\x01\0\0\0x\0");
        extra[4..8].copy_from_slice(&50u32.to_le_bytes());
        assert_eq!(parse_play_wav(&extra), parse_play_wav(&quorum_wav()));
        // A RIFF size that does not match the input length is accepted too.
        extra[4..8].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(parse_play_wav(&extra), parse_play_wav(&quorum_wav()));
    }

    #[test]
    fn streamed_wav_with_unset_sizes_reads_to_the_end() {
        // Every helper must accept this; a stricter platform-only check would fail here.
        for unset in [u32::MAX, 0] {
            let mut streamed = quorum_wav();
            streamed[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
            streamed[40..44].copy_from_slice(&unset.to_le_bytes());
            streamed.extend_from_slice(&[1, 0]);
            assert_eq!(parse_play_wav(&streamed), Ok(vec![i16::MIN, i16::MAX, 1]));
        }
        // A data size past the end of the input also reads what is there.
        let mut long = quorum_wav();
        long[40..44].copy_from_slice(&1_000u32.to_le_bytes());
        assert_eq!(parse_play_wav(&long), Ok(vec![i16::MIN, i16::MAX]));
    }

    #[test]
    fn s16le_clamps_and_rounds() {
        let bytes = to_s16le(&[0.0, 1.0, -1.0, 2.0, -2.0, f32::NAN, 0.5]);
        let expected = [0, 32_767, -32_767, 32_767, -32_767, 0, 16_384];
        assert_eq!(samples(&bytes), expected);
    }

    #[test]
    fn resampling_48k_to_16k_averages_threes() {
        let mut r = Resampler::new(48_000, TARGET_RATE);
        let out = r.push(&[3.0, 0.0, 0.0, 1.0, 1.0, 1.0, 9.0]);
        assert!(close(&out, &[1.0, 1.0]));
        // The leftover sample joins the next buffer.
        assert!(close(&r.push(&[0.0, 0.0]), &[3.0]));
    }

    #[test]
    fn resampling_keeps_a_constant_and_the_duration() {
        let mut r = Resampler::new(44_100, TARGET_RATE);
        let mut out = Vec::new();
        // One second in uneven buffers.
        for len in [441usize, 1_000, 7, 42_652] {
            out.extend(r.push(&vec![0.5; len]));
        }
        assert!((15_998..=16_000).contains(&out.len()), "{}", out.len());
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-5));
    }

    #[test]
    fn resampling_does_not_depend_on_buffer_boundaries() {
        let input: Vec<f32> = (0..4_800).map(|i| ((i as f32) * 0.01).sin()).collect();
        let mut whole = Resampler::new(48_000, TARGET_RATE);
        let a = whole.push(&input);
        let mut split = Resampler::new(48_000, TARGET_RATE);
        let mut b = Vec::new();
        for part in input.chunks(97) {
            b.extend(split.push(part));
        }
        assert_eq!(a.len(), 1_600);
        assert!(close(&a, &b));
    }

    #[test]
    fn same_rate_passes_through() {
        let mut r = Resampler::new(TARGET_RATE, TARGET_RATE);
        assert!(close(&r.push(&[0.1, 0.2, 0.3]), &[0.1, 0.2, 0.3]));
    }

    #[test]
    fn frames_match_the_app_reader() {
        assert_eq!(frame(CHANNEL_MIC, &[9, 8]), [1, 2, 0, 0, 0, 9, 8]);
        assert_eq!(frame(CHANNEL_CALL, &[]), [0, 0, 0, 0, 0]);
    }

    #[test]
    fn frame_length_is_a_little_endian_u32_and_the_payload_is_verbatim() {
        // 70_000 = 0x0001_1170 needs three length bytes, so byte order and width both matter.
        let payload: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let framed = frame(CHANNEL_CALL, &payload);
        assert_eq!(framed.len(), 5 + payload.len());
        assert_eq!(framed[0], CHANNEL_CALL);
        assert_eq!(framed[1..5], [0x70, 0x11, 0x01, 0x00]);
        assert_eq!(framed[5..], payload[..]);
        assert_eq!(frame(CHANNEL_MIC, &[1])[0], 1);
        assert_ne!(CHANNEL_CALL, CHANNEL_MIC);
    }
}
