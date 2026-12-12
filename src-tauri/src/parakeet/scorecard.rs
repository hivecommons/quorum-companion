//! The spike B scorecard harness (hivecommons/hive#21410): the measurements that do not need
//! the shared consented fixture, as ignored tests so CI never runs them and nothing here is
//! reachable from the capture path. `scripts/spike-b/measure.sh` runs each one and collects the
//! numbers that go into SPIKE-B.md:
//!
//! - `spike_b_first_use`: the model download (when the cache is empty) and the cold first load,
//!   on this machine, plus one transcription to prove the pipeline works;
//! - `spike_b_soak`: the pipeline over looped test audio for a fixed window (default 30
//!   minutes), while the script samples CPU and memory of this process;
//! - `spike_b_fixture`: the shared fixture (phrase-NN.raw plus transcript.jsonl, the same unit
//!   `tools/smart-turn/fixture/prepare.sh` in quorum produces), emitting the hypotheses the
//!   `wer.py` scorer turns into word error rate and hotword recall. Fixture-pending until the
//!   operator records it (hivecommons/hive#21472).
//!
//! Environment: `QUORUM_SPIKE_B_MODEL_DIR` (model cache; a fresh directory measures the
//! download), `QUORUM_SPIKE_B_AUDIO` (raw s16le 16 kHz mono test audio), and
//! `QUORUM_SPIKE_B_SOAK_SECS` (soak window, default 1800).

#![cfg(test)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{download, is_downloaded, Engine, Paths};
use crate::denoise::SAMPLE_RATE_HZ;

/// The directory the harness keeps the model and its results in.
fn model_dir() -> PathBuf {
    std::env::var("QUORUM_SPIKE_B_MODEL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("qc-spike-b-model"))
}

/// The ONNX Runtime the bundle ships, as scripts/fetch-smart-turn.sh stages it.
fn runtime() -> PathBuf {
    let staged = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("smart-turn");
    if staged.join(crate::smart_turn::RUNTIME_FILE).exists() {
        return staged.join(crate::smart_turn::RUNTIME_FILE);
    }
    // Fall back to the system copy when the bundle's is not staged.
    PathBuf::from("/opt/homebrew/lib/libonnxruntime.dylib")
}

fn paths() -> Paths {
    Paths {
        runtime: runtime(),
        model_dir: model_dir(),
    }
}

/// Reads raw s16le mono 16 kHz PCM, split into utterance-sized phrases the way
/// quorum's fixture prepare.sh cuts them, or one file as a single utterance.
fn read_pcm(path: &str) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect()
}

/// 16 kHz mono audio with a pause of `silence_ms` between phrases of `phrase_ms`.
fn pcm_with_pauses(pcm: &[i16], phrase_ms: usize, silence_ms: usize) -> Vec<i16> {
    let phrase = phrase_ms * SAMPLE_RATE_HZ / 1000;
    let gap = silence_ms * SAMPLE_RATE_HZ / 1000;
    let mut out = Vec::new();
    for chunk in pcm.chunks(phrase) {
        out.extend_from_slice(chunk);
        out.extend(std::iter::repeat_n(0i16, gap));
    }
    out
}

/// Loads the engine, downloading the model first when the cache is empty, and prints the
/// timings the scorecard carries: download (first use only), cold load, and warm load.
fn load_engine() -> Engine {
    let paths = paths();
    let fresh = !is_downloaded(&paths.model_dir);
    if fresh {
        let started = Instant::now();
        let mut last_percent = 0u8;
        download(&paths.model_dir, |p| {
            if p.percent >= last_percent + 25 || p.percent == 100 {
                last_percent = p.percent;
                eprintln!(
                    "parakeet: download {}% ({:.1} s elapsed)",
                    p.percent,
                    started.elapsed().as_secs_f64()
                );
            }
        })
        .expect("download");
        eprintln!(
            "SCORECARD model_download_seconds {}",
            started.elapsed().as_secs_f64()
        );
    } else {
        eprintln!("SCORECARD model_download_seconds cached (already on disk)");
    }
    let started = Instant::now();
    let engine = Engine::new();
    engine.load(&paths.model_dir, &paths.runtime).expect("load");
    eprintln!(
        "SCORECARD first_load_seconds {}",
        started.elapsed().as_secs_f64()
    );
    engine
}

fn test_audio() -> Vec<i16> {
    match std::env::var("QUORUM_SPIKE_B_AUDIO") {
        Ok(path) => read_pcm(&path),
        Err(_) => {
            // A 440 Hz tone is not speech; the harness still measures cost, and the
            // transcription smoke asserts only that the pipeline runs.
            (0..SAMPLE_RATE_HZ * 10)
                .map(|i| ((i as f32 * 0.028).sin() * 8000.0) as i16)
                .collect()
        }
    }
}

#[test]
#[ignore = "the spike B scorecard harness; run by scripts/spike-b/measure.sh"]
fn spike_b_first_use() {
    let engine = load_engine();
    let pcm = test_audio();
    let samples: Vec<f32> = pcm.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
    let started = Instant::now();
    let text = engine.transcribe(&samples).expect("transcribe");
    let seconds = started.elapsed().as_secs_f64();
    let audio_seconds = pcm.len() as f64 / SAMPLE_RATE_HZ as f64;
    eprintln!(
        "SCORECARD first_transcription_seconds {seconds:.3} for {audio_seconds:.1} s of audio (RTF {:.2})",
        seconds / audio_seconds
    );
    eprintln!("SCORECARD first_transcription_text {text:?}");
}

#[test]
#[ignore = "the spike B scorecard harness; run by scripts/spike-b/measure.sh"]
fn spike_b_soak() {
    let engine = load_engine();
    let window = std::env::var("QUORUM_SPIKE_B_SOAK_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(1800);
    let pcm = pcm_with_pauses(&test_audio(), 4000, 900);
    let samples: Vec<f32> = pcm.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
    let started = Instant::now();
    let mut utterances = 0usize;
    let mut transcribe_seconds = 0.0f64;
    while started.elapsed() < Duration::from_secs(window) {
        let t = Instant::now();
        engine.transcribe(&samples).expect("transcribe");
        transcribe_seconds += t.elapsed().as_secs_f64();
        utterances += 1;
    }
    let elapsed = started.elapsed().as_secs_f64();
    eprintln!(
        "SCORECARD soak_seconds {elapsed:.0} utterances {utterances} transcribe_seconds {transcribe_seconds:.1} duty {:.3}",
        transcribe_seconds / elapsed
    );
}

#[test]
#[ignore = "the spike B scorecard harness; fixture-pending (hivecommons/hive#21472); run by scripts/spike-b/score.sh"]
fn spike_b_fixture() {
    let fixture = std::env::var("QUORUM_SPIKE_B_FIXTURE").expect("QUORUM_SPIKE_B_FIXTURE");
    let dir = PathBuf::from(&fixture);
    let transcript = std::fs::read_to_string(dir.join("transcript.jsonl"))
        .unwrap_or_else(|e| panic!("transcript.jsonl: {e}"));
    let mut phrases: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("phrase-") && n.ends_with(".raw"))
        })
        .collect();
    phrases.sort();
    let lines: Vec<&str> = transcript
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        phrases.len(),
        lines.len(),
        "one phrase file per transcript line"
    );
    let engine = load_engine();
    let mut out = String::new();
    for (phrase, line) in phrases.iter().zip(lines) {
        let reference: serde_json::Value = serde_json::from_str(line).expect("transcript line");
        let pcm = read_pcm(&phrase.to_string_lossy());
        let samples: Vec<f32> = pcm.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
        let started = Instant::now();
        let text = engine.transcribe(&samples).expect("transcribe");
        let latency_ms = started.elapsed().as_millis();
        let hypothesis = serde_json::json!({
            "utterance": reference["utterance"],
            "case_file": reference["case_file"],
            "speaker": reference["speaker"],
            "text": text,
            "reference": reference["text"],
            "audio_ms": pcm.len() * 1000 / SAMPLE_RATE_HZ,
            "stt_ms": latency_ms,
        });
        out.push_str(&hypothesis.to_string());
        out.push('\n');
    }
    let sink =
        std::env::var("QUORUM_SPIKE_B_HYPOTHESES").unwrap_or_else(|_| "hypotheses.jsonl".into());
    std::fs::write(&sink, out).expect("write hypotheses");
    eprintln!("SCORECARD hypotheses written to {sink}");
}
