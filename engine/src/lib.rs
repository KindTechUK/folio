//! In-process, CPU-only ASR + speaker diarization engine.
//!
//! Wraps the official k2-fsa `sherpa-onnx` Rust crate and emits the project's
//! JSON transcript contract (`core/src/types.ts`): `{ segments: [{ start, end,
//! text, speaker, words: [{ word, start, end, speaker }] }] }`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub mod decode;
pub mod merge;
pub mod resample;
pub mod segment;
pub mod sherpa;
pub mod speakers;
pub mod vocab;

pub use decode::{decode_to_16k_mono, decode_to_16k_mono_with_progress, probe_duration_s};
pub use resample::StreamResampler;
pub use sherpa::{Diarizer, Recognizer, SherpaEngine, Vad, VadProfile};
pub use vocab::{SkippedLine, Vocabulary};

/// A progress update emitted during the pipeline so the UI can render a
/// determinate bar instead of a blocking spinner. `fraction` is in `[0, 1]`.
///
/// Serializes to the shape consumed by `app/src/progress.ts` (the Tauri
/// `transcribe-progress` event payload).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Progress {
    /// One of `"decoding" | "loading" | "segmenting" | "transcribing" | "diarizing" | "done"`.
    pub stage: String,
    /// Units completed so far within the current stage.
    pub done: u32,
    /// Total units in the current stage (`0` when indeterminate).
    pub total: u32,
    /// Overall completion fraction in `[0, 1]`.
    pub fraction: f32,
}

impl Progress {
    /// Build a `Progress` clamping `fraction` into `[0, 1]`.
    pub fn new(stage: &str, done: u32, total: u32, fraction: f32) -> Self {
        Self {
            stage: stage.to_string(),
            done,
            total,
            fraction: fraction.clamp(0.0, 1.0),
        }
    }
}

/// A progress sink: a `Sync` callback so it can be shared across the
/// `spawn_blocking` boundary in the Tauri command. Tests pass a no-op `&|_| {}`.
pub type ProgressSink<'a> = dyn Fn(Progress) + Sync + 'a;

/// Progress-bar fraction bands, so the pipeline's phases map onto ONE monotonic
/// `[0, 1]` bar with honest per-phase advancement (see the `transcribe` command and
/// [`sherpa::SherpaEngine::transcribe`]): decode → `[0, DECODE_END]`, model load
/// holds at `DECODE_END` ("loading"), VAD → `[DECODE_END, VAD_END]`
/// ("segmenting"), transcription → `[VAD_END, TRANSCRIBE_END]`, then
/// diarize/done fill the remainder.
pub const PROGRESS_DECODE_END: f32 = 0.15;
pub const PROGRESS_VAD_END: f32 = 0.30;
pub const PROGRESS_TRANSCRIBE_END: f32 = 0.95;

/// A single recognized word with timing and (optionally) its diarized speaker.
///
/// Mirrors `Word` in `core/src/types.ts`. `speaker` and `original` are omitted
/// from the JSON when absent. Word-level timestamps are a PLAYBACK AID ONLY,
/// not an edit surface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Word {
    pub word: String,
    pub start: f64,
    pub end: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// What the model wrote, when the vocabulary replaced it (see [`vocab`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

/// An engine segment carrying word-level detail. Mirrors `Segment` in
/// `core/src/types.ts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    pub words: Vec<Word>,
}

/// The top-level sidecar. Serializes to `{ "segments": [...] }`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Transcript {
    pub segments: Vec<Segment>,
}

/// A diarization output span: `speaker` is talking from `start` to `end`
/// (seconds). Mirrors `SpeakerSegment` in `core/src/types.ts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakerSpan {
    pub speaker: String,
    pub start: f64,
    pub end: f64,
}

/// An ASR segment before speaker assignment: timing + text + words (words carry
/// no speaker yet).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AsrSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub words: Vec<Word>,
}

/// Which ASR model to use. All run through the same sherpa-onnx
/// `OfflineRecognizer`; they differ in recognizer config and on-disk layout
/// (see [`AsrModel::family`] and [`AsrModel::asr_files`]).
///
/// Only `SmallEn`, `MediumEn` and `ParakeetV2` ship in signed model packs. The
/// others are evaluation candidates for `tools/asr-bench`
/// (`docs/research/voice2text-lessons-2026-11.md`), loaded from a dev
/// `models/` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AsrModel {
    SmallEn,
    MediumEn,
    /// NVIDIA Parakeet-TDT-0.6B-v2 (English), int8 NeMo transducer. The default:
    /// on CPU ~6x faster than `small.en` and ~24x faster than `medium.en`, and
    /// emits native word timestamps (our int8 Whisper decoders lack
    /// cross-attention outputs and fall back to spread timings).
    #[default]
    ParakeetV2,
    /// Parakeet-TDT-0.6B-v3 (25 European languages), int8.
    ParakeetV3,
    /// Moondream's Parakeet Ultra, a post-trained v3 (same architecture), int8.
    ParakeetUltra,
    /// Moondream's Parakeet Redux, v3 at 1.58 bits, exported to int8.
    ParakeetRedux,
    /// NVIDIA Parakeet Unified EN 0.6B, offline (non-streaming) export, int8.
    ParakeetUnifiedEn,
    /// Qwen3-ASR 0.6B, int8: audio encoder + autoregressive LLM decoder.
    Qwen3Asr06b,
    /// Cohere Transcribe 03-2026 (14 languages), int8 encoder-decoder.
    CohereTranscribe,
}

/// How a model is wired into the recognizer config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFamily {
    /// Whisper encoder/decoder, `<stem>-encoder/decoder.int8.onnx` + `<stem>-tokens.txt`.
    Whisper,
    /// NeMo transducer (TDT): `encoder/decoder/joiner.int8.onnx` + `tokens.txt`,
    /// native word timestamps.
    Transducer,
    /// Qwen3-ASR: `conv_frontend.onnx`, `encoder/decoder.int8.onnx`, `tokenizer/`.
    Qwen3,
    /// Cohere Transcribe: `encoder.int8.onnx` (+ external `.data`), `decoder.int8.onnx`, `tokens.txt`.
    Cohere,
}

impl AsrModel {
    /// Every model, in display order.
    pub const ALL: [AsrModel; 9] = [
        AsrModel::SmallEn,
        AsrModel::MediumEn,
        AsrModel::ParakeetV2,
        AsrModel::ParakeetV3,
        AsrModel::ParakeetUltra,
        AsrModel::ParakeetRedux,
        AsrModel::ParakeetUnifiedEn,
        AsrModel::Qwen3Asr06b,
        AsrModel::CohereTranscribe,
    ];

    /// Model subdirectory name under `models_dir`: the folder name of the
    /// sherpa-onnx `asr-models` release archive, e.g.
    /// `sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8`.
    pub fn dir(&self) -> &'static str {
        match self {
            AsrModel::SmallEn => "sherpa-onnx-whisper-small.en",
            AsrModel::MediumEn => "sherpa-onnx-whisper-medium.en",
            AsrModel::ParakeetV2 => "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
            AsrModel::ParakeetV3 => "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
            AsrModel::ParakeetUltra => "sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8",
            AsrModel::ParakeetRedux => "sherpa-onnx-nemo-parakeet-tdt-0.6b-redux-int8",
            AsrModel::ParakeetUnifiedEn => "sherpa-onnx-nemo-parakeet-unified-en-0.6b-int8-non-streaming",
            AsrModel::Qwen3Asr06b => "sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25",
            AsrModel::CohereTranscribe => "sherpa-onnx-cohere-transcribe-14-lang-int8-2026-04-01",
        }
    }

    /// Short identifier, e.g. `small.en` or `parakeet-tdt-0.6b-v2`. For
    /// Whisper it is also the file-name stem (`small.en-encoder.int8.onnx`);
    /// for every other family it is display-only and NOT used to build file
    /// paths (see [`AsrModel::asr_files`]).
    pub fn stem(&self) -> &'static str {
        match self {
            AsrModel::SmallEn => "small.en",
            AsrModel::MediumEn => "medium.en",
            AsrModel::ParakeetV2 => "parakeet-tdt-0.6b-v2",
            AsrModel::ParakeetV3 => "parakeet-tdt-0.6b-v3",
            AsrModel::ParakeetUltra => "parakeet-tdt-0.6b-ultra",
            AsrModel::ParakeetRedux => "parakeet-tdt-0.6b-redux",
            AsrModel::ParakeetUnifiedEn => "parakeet-unified-en-0.6b",
            AsrModel::Qwen3Asr06b => "qwen3-asr-0.6b",
            AsrModel::CohereTranscribe => "cohere-transcribe",
        }
    }

    /// Parse a [`AsrModel::stem`] (or its common short forms), e.g. for CLI flags.
    pub fn from_name(name: &str) -> Option<AsrModel> {
        let found = AsrModel::ALL.into_iter().find(|m| m.stem() == name);
        found.or(match name {
            "small" => Some(AsrModel::SmallEn),
            "medium" => Some(AsrModel::MediumEn),
            "parakeet" | "parakeet-v2" => Some(AsrModel::ParakeetV2),
            "parakeet-v3" => Some(AsrModel::ParakeetV3),
            "parakeet-ultra" | "ultra" => Some(AsrModel::ParakeetUltra),
            "parakeet-redux" | "redux" => Some(AsrModel::ParakeetRedux),
            "parakeet-unified-en" | "unified-en" => Some(AsrModel::ParakeetUnifiedEn),
            "qwen3-asr" | "qwen3" => Some(AsrModel::Qwen3Asr06b),
            "cohere" => Some(AsrModel::CohereTranscribe),
            _ => None,
        })
    }

    pub fn family(&self) -> ModelFamily {
        match self {
            AsrModel::SmallEn | AsrModel::MediumEn => ModelFamily::Whisper,
            AsrModel::ParakeetV2
            | AsrModel::ParakeetV3
            | AsrModel::ParakeetUltra
            | AsrModel::ParakeetRedux
            | AsrModel::ParakeetUnifiedEn => ModelFamily::Transducer,
            AsrModel::Qwen3Asr06b => ModelFamily::Qwen3,
            AsrModel::CohereTranscribe => ModelFamily::Cohere,
        }
    }

    /// True for NeMo transducer models (encoder/decoder/joiner, native word
    /// timestamps, beam search and hotwords possible).
    pub fn is_transducer(&self) -> bool {
        self.family() == ModelFamily::Transducer
    }

    /// Whether the record (an import, or a recording's saved transcript) is
    /// decoded in energy-cut pieces ([`crate::sherpa::PIECE_S`]) rather than
    /// VAD utterances. Only the transducers, which were benched on them:
    /// pieces include silence, which Whisper and Cohere fill with invented
    /// text, and Qwen3 has a short output budget.
    pub fn decodes_pieces(&self) -> bool {
        self.is_transducer()
    }

    /// The model-relative ASR file paths (relative to `models_dir`), NOT
    /// including the Silero VAD or diarization models. The single source of
    /// truth [`required_model_files`] builds on.
    pub fn asr_files(&self) -> Vec<String> {
        let dir = self.dir();
        let files: &[&str] = match self.family() {
            ModelFamily::Transducer => {
                &["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"]
            }
            ModelFamily::Qwen3 => &[
                "conv_frontend.onnx",
                "encoder.int8.onnx",
                "decoder.int8.onnx",
                "tokenizer/vocab.json",
                "tokenizer/merges.txt",
                "tokenizer/tokenizer_config.json",
            ],
            ModelFamily::Cohere => &[
                "encoder.int8.onnx",
                "encoder.int8.onnx.data",
                "decoder.int8.onnx",
                "tokens.txt",
            ],
            ModelFamily::Whisper => {
                let stem = self.stem();
                return vec![
                    format!("{dir}/{stem}-encoder.int8.onnx"),
                    format!("{dir}/{stem}-decoder.int8.onnx"),
                    format!("{dir}/{stem}-tokens.txt"),
                ];
            }
        };
        files.iter().map(|f| format!("{dir}/{f}")).collect()
    }
}

/// Decoding search for transducer models. Other families ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Decoding {
    /// `greedy_search`: the shipped default. sherpa-onnx #3267 reported
    /// `modified_beam_search` returning empty or invented text on Parakeet-TDT.
    #[default]
    Greedy,
    /// `modified_beam_search` with this many active paths. Needed for hotwords.
    Beam { max_active_paths: i32 },
}

/// Words the recognizer should listen for (contextual biasing).
///
/// Transducers read `file` (one phrase per line) and need [`Decoding::Beam`];
/// `score` is the per-token bonus. Qwen3-ASR takes the phrases as a prompt and
/// ignores `score`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hotwords {
    pub file: PathBuf,
    pub score: f32,
}

/// Engine configuration.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Directory holding all model files; [`required_model_files`] paths are
    /// relative to it.
    pub models_dir: PathBuf,
    pub asr_model: AsrModel,
    pub num_threads: i32,
    /// Fixed speaker count, or `None` to auto-detect via the clustering
    /// threshold.
    pub num_speakers: Option<u32>,
    /// Run speaker diarization and merge speakers into the transcript. Off by
    /// default: measured speaker quality on real audio was poor enough that
    /// labels hurt; when off, segments/words are speaker-less.
    pub diarize: bool,
    /// Transducer search. Greedy unless an evaluation says otherwise.
    pub decoding: Decoding,
    /// Optional contextual biasing; `None` in the app today.
    pub hotwords: Option<Hotwords>,
}

impl EngineConfig {
    pub fn new(models_dir: impl AsRef<Path>) -> Self {
        Self {
            models_dir: models_dir.as_ref().to_path_buf(),
            asr_model: AsrModel::default(),
            num_threads: 4,
            num_speakers: None,
            diarize: false,
            decoding: Decoding::Greedy,
            hotwords: None,
        }
    }
}

/// Fallback speaker label when no diarized span can be matched to a word.
pub const UNKNOWN_SPEAKER: &str = "UNKNOWN";

/// Silero VAD model file (relative to `models_dir`). Always required.
pub const VAD_MODEL: &str = "silero_vad.onnx";
/// Pyannote segmentation model (relative to `models_dir`). Diarization only.
pub const SEG_MODEL: &str = "sherpa-onnx-pyannote-segmentation-3-0/model.onnx";
/// 3D-Speaker embedding model (relative to `models_dir`). Diarization only.
pub const EMB_MODEL: &str = "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx";

/// The RELATIVE model-file paths (forward-slash) the engine needs for the given
/// `asr_model` / `diarize` combination. The single source of truth shared by
/// [`SherpaEngine::new`]'s existence check and the verified-pack resolver, so
/// the two can never drift.
pub fn required_model_files(asr_model: AsrModel, diarize: bool) -> Vec<String> {
    let mut files = transcription_model_files(asr_model);
    if diarize {
        files.extend(speaker_model_files());
    }
    files
}

/// The RELATIVE model-file paths transcription needs (the ASR model's files and
/// Silero VAD): what a transcription pack must provide.
pub fn transcription_model_files(asr_model: AsrModel) -> Vec<String> {
    let mut files = asr_model.asr_files();
    files.push(VAD_MODEL.to_string());
    files
}

/// The RELATIVE model-file paths diarization needs: what [`Diarizer::new`]
/// checks for, and what a speaker-detection pack must provide.
pub fn speaker_model_files() -> Vec<String> {
    vec![SEG_MODEL.to_string(), EMB_MODEL.to_string()]
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("model file not found: {0}")]
    ModelNotFound(PathBuf),
    #[error("audio error: {0}")]
    Audio(String),
    #[error("sherpa-onnx error: {0}")]
    Sherpa(String),
}

/// The stable adapter interface. An implementation does the
/// two heavy steps; `process` stitches their outputs into the contract via
/// [`merge`].
pub trait TranscriptionEngine {
    /// Transcribe 16 kHz mono `samples` into word-bearing segments.
    ///
    /// `progress` is called as the transcription advances (e.g. once per VAD
    /// chunk) with the `"transcribing"` stage so the UI can show a determinate
    /// bar. Implementations that have no incremental progress may ignore it.
    fn transcribe(
        &self,
        samples: &[f32],
        sample_rate: u32,
        progress: &ProgressSink<'_>,
    ) -> anyhow::Result<Vec<AsrSegment>>;

    /// Diarize 16 kHz mono `samples` into speaker spans. `num_speakers = None`
    /// auto-detects.
    fn diarize(
        &self,
        samples: &[f32],
        sample_rate: u32,
        num_speakers: Option<u32>,
    ) -> anyhow::Result<Vec<SpeakerSpan>>;
}

/// Run the pipeline into the contract.
///
/// When `cfg.diarize` is `true`: transcribe + diarize + merge (speaker labels).
/// When `false` (the default): transcribe ONLY and build a speaker-less
/// transcript (segment + word `speaker: None`) for plain paragraph QA mode —
/// `diarize` is never called.
/// `progress` receives the engine's per-chunk updates, a `diarizing` event
/// before diarization, and `done` (100%) last; decode progress is the caller's
/// job. Pass `&|_| {}` to ignore progress.
pub fn process<E: TranscriptionEngine>(
    engine: &E,
    samples: &[f32],
    sample_rate: u32,
    cfg: &EngineConfig,
    progress: &ProgressSink<'_>,
) -> anyhow::Result<Transcript> {
    let asr = engine.transcribe(samples, sample_rate, progress)?;

    let transcript = if cfg.diarize {
        progress(Progress::new("diarizing", 0, 1, 0.95));
        let spans = engine.diarize(samples, sample_rate, cfg.num_speakers)?;
        let mut transcript = merge::merge(&asr, &spans);
        speakers::number_by_first_word(&mut transcript);
        transcript
    } else {
        merge::from_asr(&asr)
    };

    progress(Progress::new("done", 1, 1, 1.0));
    Ok(transcript)
}

/// Load a WAV as 16 kHz mono `f32` samples in `[-1, 1)`.
///
/// Asserts 16 kHz, single channel, 16-bit PCM (normalized as `i16 / 32768.0`).
/// Returns `(samples, sample_rate)`.
pub fn load_wav_16k_mono(path: impl AsRef<Path>) -> anyhow::Result<(Vec<f32>, u32)> {
    let path = path.as_ref();
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| EngineError::Audio(format!("opening {}: {e}", path.display())))?;
    let spec = reader.spec();
    if spec.channels != 1 {
        return Err(EngineError::Audio(format!(
            "expected mono, got {} channels",
            spec.channels
        ))
        .into());
    }
    if spec.sample_rate != 16_000 {
        return Err(EngineError::Audio(format!(
            "expected 16000 Hz, got {} Hz",
            spec.sample_rate
        ))
        .into());
    }
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err(EngineError::Audio(format!(
            "expected 16-bit PCM, got {:?} / {} bits",
            spec.sample_format, spec.bits_per_sample
        ))
        .into());
    }
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / 32768.0))
        .collect::<Result<_, _>>()
        .map_err(|e| EngineError::Audio(format!("decoding samples: {e}")))?;
    Ok((samples, spec.sample_rate))
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::cell::Cell;

    /// A model-free `TranscriptionEngine`: returns canned ASR segments and
    /// records whether `diarize` was called.
    struct MockEngine {
        diarize_called: Cell<bool>,
    }

    impl MockEngine {
        fn new() -> Self {
            Self { diarize_called: Cell::new(false) }
        }
    }

    impl TranscriptionEngine for MockEngine {
        fn transcribe(
            &self,
            _samples: &[f32],
            _sample_rate: u32,
            progress: &ProgressSink<'_>,
        ) -> anyhow::Result<Vec<AsrSegment>> {
            // Emit two transcribing ticks to mimic a 2-chunk VAD pass.
            progress(Progress::new("transcribing", 1, 2, 0.5));
            progress(Progress::new("transcribing", 2, 2, 0.9));
            Ok(vec![AsrSegment {
                start: 0.0,
                end: 2.0,
                text: "hello world".into(),
                words: vec![
                    Word { word: "hello".into(), start: 0.0, end: 1.0, speaker: None, original: None },
                    Word { word: "world".into(), start: 1.0, end: 2.0, speaker: None, original: None },
                ],
            }])
        }

        fn diarize(
            &self,
            _samples: &[f32],
            _sample_rate: u32,
            _num_speakers: Option<u32>,
        ) -> anyhow::Result<Vec<SpeakerSpan>> {
            self.diarize_called.set(true);
            Ok(vec![
                SpeakerSpan { speaker: "SPEAKER_00".into(), start: 0.0, end: 1.0 },
                SpeakerSpan { speaker: "SPEAKER_01".into(), start: 1.0, end: 2.0 },
            ])
        }
    }

    #[test]
    fn process_without_diarize_emits_no_speakers_and_skips_diarize() {
        let engine = MockEngine::new();
        let cfg = EngineConfig::new("models");
        assert!(!cfg.diarize, "diarize must default to false");

        let t = process(&engine, &[0.0_f32; 16], 16_000, &cfg, &|_| {}).unwrap();

        assert!(!engine.diarize_called.get(), "diarize must NOT be called when off");
        for seg in &t.segments {
            assert_eq!(seg.speaker, None, "segment speaker must be None");
            for w in &seg.words {
                assert_eq!(w.speaker, None, "word speaker must be None");
            }
        }
    }

    #[test]
    fn process_with_diarize_merges_speakers() {
        let engine = MockEngine::new();
        let mut cfg = EngineConfig::new("models");
        cfg.diarize = true;

        let t = process(&engine, &[0.0_f32; 16], 16_000, &cfg, &|_| {}).unwrap();

        assert!(engine.diarize_called.get(), "diarize must be called when on");
        let words = &t.segments[0].words;
        assert_eq!(words[0].speaker.as_deref(), Some("SPEAKER_00"));
        assert_eq!(words[1].speaker.as_deref(), Some("SPEAKER_01"));
        assert!(t.segments[0].speaker.is_some(), "segment speaker must be set");
    }

    #[test]
    fn process_emits_progress_with_monotonic_fraction_and_stages() {
        let engine = MockEngine::new();
        let mut cfg = EngineConfig::new("models");
        cfg.diarize = true; // exercise the diarizing stage too

        // The sink is `Sync` (it must cross `spawn_blocking` in the command), so
        // collect through a Mutex rather than a RefCell.
        let events = std::sync::Mutex::new(Vec::<Progress>::new());
        process(&engine, &[0.0_f32; 16], 16_000, &cfg, &|p| {
            events.lock().unwrap().push(p);
        })
        .unwrap();

        let events = events.into_inner().unwrap();
        assert!(events.len() >= 4, "expected several progress events");

        // Last event is done at 100%. (decode/load/VAD progress is emitted by
        // the caller/engine, not `process`, so the first event here is the
        // mock's transcribing tick.)
        let last = events.last().unwrap();
        assert_eq!(last.stage, "done");
        assert_eq!(last.fraction, 1.0);

        // Stages appear in pipeline order and fraction never decreases.
        let stages: Vec<&str> = events.iter().map(|p| p.stage.as_str()).collect();
        assert!(stages.contains(&"transcribing"));
        assert!(stages.contains(&"diarizing"));
        let mut prev = -1.0_f32;
        for p in &events {
            assert!(
                p.fraction >= prev - f32::EPSILON,
                "fraction must be monotonic non-decreasing, got {} after {}",
                p.fraction,
                prev
            );
            assert!((0.0..=1.0).contains(&p.fraction), "fraction in [0,1]");
            prev = p.fraction;
        }
    }

    #[test]
    fn progress_new_clamps_fraction() {
        assert_eq!(Progress::new("decoding", 0, 1, 2.0).fraction, 1.0);
        assert_eq!(Progress::new("decoding", 0, 1, -1.0).fraction, 0.0);
    }

    #[test]
    fn parakeet_uses_transducer_file_layout() {
        // Transducer layout: encoder/decoder/joiner + tokens (no `<stem>-`
        // prefix), plus Silero VAD. NO Whisper-style `-encoder.int8.onnx`.
        let files = required_model_files(AsrModel::ParakeetV2, false);
        let dir = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";
        assert!(files.contains(&format!("{dir}/encoder.int8.onnx")));
        assert!(files.contains(&format!("{dir}/decoder.int8.onnx")));
        assert!(files.contains(&format!("{dir}/joiner.int8.onnx")), "transducer needs a joiner");
        assert!(files.contains(&format!("{dir}/tokens.txt")));
        assert!(files.contains(&VAD_MODEL.to_string()));
        assert!(AsrModel::ParakeetV2.is_transducer());
        assert!(
            !files.iter().any(|f| f.contains("-encoder.int8.onnx")),
            "transducer must not use the Whisper <stem>-encoder naming: {files:?}"
        );
    }

    /// Pieces include silence, which Whisper and Cohere fill with invented
    /// text, and Qwen3 has a short output budget: only the transducers take
    /// the record in energy pieces.
    #[test]
    fn only_transducers_decode_the_record_in_energy_pieces() {
        use AsrModel::*;
        for model in [ParakeetV2, ParakeetV3, ParakeetUltra, ParakeetRedux, ParakeetUnifiedEn] {
            assert!(model.decodes_pieces(), "{model:?}");
        }
        for model in [SmallEn, MediumEn, Qwen3Asr06b, CohereTranscribe] {
            assert!(!model.decodes_pieces(), "{model:?}");
        }
    }

    #[test]
    fn parakeet_family_candidates_share_the_transducer_layout() {
        let cases = [
            (AsrModel::ParakeetV3, "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"),
            (AsrModel::ParakeetUltra, "sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8"),
            (AsrModel::ParakeetRedux, "sherpa-onnx-nemo-parakeet-tdt-0.6b-redux-int8"),
            (
                AsrModel::ParakeetUnifiedEn,
                "sherpa-onnx-nemo-parakeet-unified-en-0.6b-int8-non-streaming",
            ),
        ];
        for (model, dir) in cases {
            assert!(model.is_transducer(), "{model:?}");
            assert_eq!(
                model.asr_files(),
                vec![
                    format!("{dir}/encoder.int8.onnx"),
                    format!("{dir}/decoder.int8.onnx"),
                    format!("{dir}/joiner.int8.onnx"),
                    format!("{dir}/tokens.txt"),
                ]
            );
        }
    }

    #[test]
    fn qwen3_and_cohere_use_their_release_archive_layouts() {
        let q = "sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25";
        assert_eq!(
            AsrModel::Qwen3Asr06b.asr_files(),
            vec![
                format!("{q}/conv_frontend.onnx"),
                format!("{q}/encoder.int8.onnx"),
                format!("{q}/decoder.int8.onnx"),
                format!("{q}/tokenizer/vocab.json"),
                format!("{q}/tokenizer/merges.txt"),
                format!("{q}/tokenizer/tokenizer_config.json"),
            ]
        );
        let c = "sherpa-onnx-cohere-transcribe-14-lang-int8-2026-04-01";
        assert_eq!(
            AsrModel::CohereTranscribe.asr_files(),
            vec![
                format!("{c}/encoder.int8.onnx"),
                format!("{c}/encoder.int8.onnx.data"),
                format!("{c}/decoder.int8.onnx"),
                format!("{c}/tokens.txt"),
            ]
        );
        assert!(!AsrModel::Qwen3Asr06b.is_transducer());
        assert!(!AsrModel::CohereTranscribe.is_transducer());
    }

    #[test]
    fn model_names_round_trip() {
        for m in AsrModel::ALL {
            assert_eq!(AsrModel::from_name(m.stem()), Some(m));
        }
        assert_eq!(AsrModel::from_name("parakeet"), Some(AsrModel::ParakeetV2));
        assert_eq!(AsrModel::from_name("nope"), None);
    }

    #[test]
    fn config_defaults_to_greedy_without_hotwords() {
        let cfg = EngineConfig::new("models");
        assert_eq!(cfg.decoding, Decoding::Greedy);
        assert!(cfg.hotwords.is_none());
    }

    #[test]
    fn whisper_still_uses_stem_layout_and_is_not_transducer() {
        let files = required_model_files(AsrModel::SmallEn, false);
        assert!(files.contains(&"sherpa-onnx-whisper-small.en/small.en-encoder.int8.onnx".to_string()));
        assert!(!AsrModel::SmallEn.is_transducer());
        assert!(!files.iter().any(|f| f.ends_with("joiner.int8.onnx")));
    }
}
