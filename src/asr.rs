//! Whisper through whisper.cpp (runs on the GPU via Metal): the model catalog, the language list, and
//! transcription of one stretch of audio.
use anyhow::{Context, Result, anyhow};
use std::path::PathBuf;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

pub struct ModelSpec {
    pub key: &'static str,
    pub name: &'static str,
    /// File name in the whisper.cpp model repository.
    pub file: &'static str,
    pub mb: u32,
    pub blurb: &'static str,
}

pub const DEFAULT_MODEL: &str = "turbo-q5";
pub const CATALOG: &[ModelSpec] = &[
    ModelSpec {
        key: "small-q5",
        name: "Small",
        file: "ggml-small-q5_1.bin",
        mb: 190,
        blurb: "Quickest and lightest. Good for clear English; weaker on names, accents and mixed languages.",
    },
    ModelSpec {
        key: "turbo-q5",
        name: "Turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        mb: 574,
        blurb: "Large-model accuracy at close to Small's speed. The best fit for most Macs.",
    },
    ModelSpec {
        key: "turbo",
        name: "Turbo, full precision",
        file: "ggml-large-v3-turbo.bin",
        mb: 1620,
        blurb: "The same model uncompressed. Slightly steadier on hard audio, three times the download.",
    },
    ModelSpec {
        key: "large-v3-q5",
        name: "Large v3",
        file: "ggml-large-v3-q5_0.bin",
        mb: 1080,
        blurb: "The most accurate, and several times slower. For fast Macs or when accuracy matters most.",
    },
];

pub fn spec(key: &str) -> Option<&'static ModelSpec> {
    CATALOG.iter().find(|m| m.key == key)
}

pub fn model_path(spec: &ModelSpec) -> PathBuf {
    crate::config::models_dir().join(spec.file)
}

/// Download the model file if it is not there yet.
pub fn ensure(spec: &ModelSpec, progress: &dyn Fn(u64, u64)) -> Result<PathBuf> {
    const REPO: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
    crate::download::ensure_file(&model_path(spec), &format!("{REPO}/{}", spec.file), progress)
}

pub struct Language {
    /// What settings.toml stores.
    pub key: &'static str,
    pub label: &'static str,
    /// Whisper's language code. Both Chinese scripts share "zh"; `hint` is what picks the script.
    pub code: &'static str,
    /// Opening words for Whisper's prompt: it continues in the script and style of the text before it.
    pub hint: &'static str,
}

const fn lang(key: &'static str, label: &'static str, code: &'static str, hint: &'static str) -> Language {
    Language { key, label, code, hint }
}

pub const LANGUAGES: &[Language] = &[
    lang("en", "English", "en", ""),
    lang(
        "zh-TW",
        "繁體中文  Traditional Chinese",
        "zh",
        "以下是繁體中文的句子，有時會夾雜 English。",
    ),
    lang(
        "zh-CN",
        "简体中文  Simplified Chinese",
        "zh",
        "以下是简体中文的句子，有时会夹杂 English。",
    ),
    lang("yue", "廣東話  Cantonese", "yue", "以下係廣東話嘅句子。"),
    lang("ja", "日本語  Japanese", "ja", ""),
    lang("ko", "한국어  Korean", "ko", ""),
    lang("es", "Español  Spanish", "es", ""),
    lang("fr", "Français  French", "fr", ""),
    lang("de", "Deutsch  German", "de", ""),
    lang("pt", "Português  Portuguese", "pt", ""),
    lang("it", "Italiano  Italian", "it", ""),
    lang("hi", "हिन्दी  Hindi", "hi", ""),
    lang("id", "Bahasa Indonesia", "id", ""),
    lang("vi", "Tiếng Việt  Vietnamese", "vi", ""),
    lang("th", "ไทย  Thai", "th", ""),
    lang("ru", "Русский  Russian", "ru", ""),
];

/// The languages the user picked, main one first (English if the list is empty or unknown).
pub fn chosen(keys: &[String]) -> Vec<&'static Language> {
    let v: Vec<_> = keys
        .iter()
        .filter_map(|k| LANGUAGES.iter().find(|l| l.key == k))
        .collect();
    if v.is_empty() { vec![&LANGUAGES[0]] } else { v }
}

/// A rule for the cleanup prompt saying which Chinese script to write, if the user dictates Chinese.
/// It has to say that English is left alone: without that, small models read it as "answer in Chinese".
pub fn script_rule(keys: &[String]) -> &'static str {
    match chosen(keys)
        .iter()
        .find(|l| l.code == "zh" || l.code == "yue")
        .map(|l| l.key)
    {
        Some("zh-CN") => {
            "- Words spoken in Chinese are written in Simplified characters. English words are left in English.\n"
        }
        Some(_) => {
            "- Words spoken in Chinese are written in Traditional characters, as used in Taiwan. Keep the speaker's own words. English words are left in English.\n"
        }
        None => "",
    }
}

pub struct Segment {
    pub text: String,
    /// Seconds from the start of the audio passed in.
    pub start: f32,
    pub end: f32,
}

pub struct Whisper {
    state: WhisperState,
}

const THREADS: usize = 4; // the GPU does the heavy part; these only compute the spectrogram and sample tokens

impl Whisper {
    pub fn load(spec: &ModelSpec) -> Result<Self> {
        static QUIET: std::sync::Once = std::sync::Once::new();
        QUIET.call_once(whisper_rs::install_logging_hooks); // whisper.cpp otherwise prints pages to stderr
        let path = model_path(spec);
        let mut params = WhisperContextParameters::default();
        params.flash_attn(true); // off by default in the binding; about twice as fast on Apple GPUs
        let ctx =
            WhisperContext::new_with_params(path.to_str().ok_or_else(|| anyhow!("model path is not UTF-8"))?, params)
                .with_context(|| format!("load {}", path.display()))?;
        Ok(Self {
            state: ctx.create_state()?,
        })
    }

    /// Which of `langs` is being spoken. Whisper may only write in languages the user picked, so the choice is
    /// the likeliest of those, not the likeliest overall.
    pub fn detect(&mut self, samples: &[f32], langs: &[&'static Language]) -> &'static Language {
        if langs.len() < 2 {
            return langs[0];
        }
        let probs = self
            .state
            .pcm_to_mel(&padded(samples), THREADS)
            .and_then(|_| self.state.lang_detect(0, THREADS))
            .map(|(_, p)| p)
            .unwrap_or_default();
        let p = |l: &Language| {
            whisper_rs::get_lang_id(l.code)
                .and_then(|i| probs.get(i as usize))
                .copied()
                .unwrap_or(0.0)
        };
        // first wins ties, so the main language is the fallback
        langs
            .iter()
            .copied()
            .rev()
            .max_by(|a, b| p(a).total_cmp(&p(b)))
            .unwrap_or(langs[0])
    }

    /// Transcribe 16 kHz mono audio. `prompt` is text Whisper treats as what was said just before.
    /// `long` is for whole recordings: beam search, context carried from one 30 s window to the next, and
    /// `progress` called with a percentage. Without it the call is tuned for speed on a short live window.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        lang: &Language,
        prompt: &str,
        long: bool,
        progress: Option<Box<dyn FnMut(i32)>>,
    ) -> Result<Vec<Segment>> {
        let mut p = FullParams::new(if long {
            SamplingStrategy::BeamSearch {
                beam_size: 5,
                patience: -1.0,
            }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        });
        p.set_n_threads(THREADS as i32);
        p.set_language(Some(lang.code));
        p.set_initial_prompt(prompt);
        p.set_no_context(!long);
        p.set_suppress_blank(true);
        p.set_suppress_nst(true);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        if let Some(f) = progress {
            p.set_progress_callback_safe(f);
        }
        if !long {
            // one segment per word, each with its own time: Whisper's own segments are usually the whole
            // window in one piece, which leaves nowhere to split a finished sentence off
            p.set_token_timestamps(true);
            p.set_split_on_word(true);
            p.set_max_len(1);
        }
        self.state.full(p, &padded(samples))?;
        let segs = (0..self.state.full_n_segments())
            .filter_map(|i| self.state.get_segment(i))
            .filter_map(|s| {
                Some(Segment {
                    text: s.to_str_lossy().ok()?.to_string(),
                    start: s.start_timestamp() as f32 / 100.0,
                    end: s.end_timestamp() as f32 / 100.0,
                })
            });
        let mut out = if long { segs.collect() } else { sentences(segs) };
        out.iter_mut().for_each(|s| s.text = s.text.trim().to_string());
        out.retain(|s| !s.text.is_empty());
        Ok(out)
    }
}

/// Words joined into sentences: a new one starts after a word that ends in sentence punctuation.
pub fn sentences(words: impl Iterator<Item = Segment>) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut open = false;
    for w in words {
        match out.last_mut() {
            Some(s) if open => {
                s.text.push_str(&w.text);
                s.end = w.end;
            }
            _ => out.push(Segment {
                text: w.text.clone(),
                ..w
            }),
        }
        let done = w.text.trim_end().ends_with(['.', '?', '!', '。', '？', '！']);
        open = !done || out.last().is_some_and(|s| s.text.trim().is_empty());
    }
    out
}

/// whisper.cpp rejects input shorter than about a second.
fn padded(samples: &[f32]) -> std::borrow::Cow<'_, [f32]> {
    const MIN: usize = 16000 * 11 / 10;
    if samples.len() >= MIN {
        samples.into()
    } else {
        let mut v = samples.to_vec();
        v.resize(MIN, 0.0);
        v.into()
    }
}
