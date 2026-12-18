//! Live dictation without splitting the audio on pauses: everything since the last settled sentence is
//! transcribed again every time a little more has been recorded. A sentence is settled once two passes in a
//! row agree on it and it lies a couple of seconds back; its audio is then dropped and its words become
//! context for the next pass, so the window Whisper sees stays short.
//!
//! This is the preview. It can stumble where two languages alternate, so when recording stops the engine
//! transcribes the whole recording once more in one piece (`whole`), and that is what gets pasted.
use crate::asr::{Language, Segment, Whisper};

const SR: f32 = 16000.0;
/// New audio needed before another pass. A pass takes 0.3–0.5 s, so in practice passes run back to back.
const STEP: usize = 6400;
/// A sentence is only settled when it ended at least this long ago: Whisper still revises its last words.
const HOLD: f32 = 2.0;
/// Past this the window is settled anyway. Whisper reads 30 s at most.
const MAX_WINDOW: f32 = 24.0;
/// A language decision is reused until this much more audio has arrived (detecting costs half a pass).
const REDETECT: f32 = 3.0;
const FRAME: usize = 320; // 20 ms
const QUIET: f32 = 0.006; // RMS below this is room noise; Whisper invents words when given only that
const TAIL_CHARS: usize = 160;

#[derive(Default)]
pub struct Update {
    /// Settled sentences, in order. Never revised.
    pub finals: Vec<String>,
    /// The words after them, as currently heard.
    pub provisional: String,
}

#[derive(Default)]
pub struct Streamer {
    audio: Vec<f32>,
    /// Segment texts of the previous pass over `audio`.
    prev: Vec<String>,
    /// Settled text, kept as context for Whisper.
    tail: String,
    lang: Option<(&'static Language, f32)>,
    passed: usize,
}

impl Streamer {
    pub fn push(&mut self, chunk: &[f32]) {
        self.audio.extend_from_slice(chunk);
    }

    pub fn due(&self) -> bool {
        self.audio.len() >= self.passed + STEP
    }

    /// One pass. `terms` are the user's own words, to bias spelling. `last` settles everything (recording stopped).
    pub fn pass(&mut self, w: &mut Whisper, langs: &[&'static Language], terms: &str, last: bool) -> Update {
        self.passed = self.audio.len();
        let Some(voiced) = last_voiced(&self.audio) else {
            // nothing but silence: keep only a moment of it, so a word that starts now isn't clipped
            let keep = if last { 0 } else { self.audio.len().min(8000) };
            self.audio.drain(..self.audio.len() - keep);
            self.passed = self.audio.len();
            self.prev.clear();
            return Update::default();
        };
        let end = (voiced + 6400).min(self.audio.len()); // trailing silence is where Whisper hallucinates
        let secs = end as f32 / SR;
        let lang = match self.lang {
            Some((l, at)) if secs < at + REDETECT => l,
            _ => {
                let l = w.detect(&self.audio[..end], langs, false);
                self.lang = Some((l, secs));
                l
            }
        };
        let prompt = format!("{}{terms}{}", lang.hint, self.tail);
        let segs = w
            .transcribe(&self.audio[..end], lang, &prompt, false, None)
            .map_err(|e| log::error!("whisper: {e:#}"))
            .unwrap_or_default();
        let k = if last {
            segs.len()
        } else {
            settled(&segs, &self.prev, secs)
        };
        let mut texts: Vec<String> = segs.iter().map(|s| s.text.clone()).collect();
        if k > 0 {
            let cut = if k == segs.len() {
                end
            } else {
                quietest_near(&self.audio[..end], segs[k - 1].end)
            };
            self.audio.drain(..cut);
            self.passed = self.audio.len();
            self.lang = None;
        }
        self.prev = texts.split_off(k);
        for t in &texts {
            self.tail.push_str(t);
            self.tail.push(' ');
        }
        let over = self.tail.chars().count().saturating_sub(TAIL_CHARS);
        self.tail = self.tail.chars().skip(over).collect();
        Update {
            finals: texts,
            provisional: crate::text::join(&self.prev),
        }
    }
}

/// Longest recording that is transcribed again in one piece at the end; it costs about a second per 30 s.
const WHOLE_MAX: usize = 16000 * 180;

/// The complete recording in one go, with Whisper's own windowing and context: slower than a live pass and
/// more accurate. None if there is nothing to hear or it is too long to make the user wait for.
pub fn whole(w: &mut Whisper, audio: &[f32], langs: &[&'static Language], terms: &str) -> Option<Vec<String>> {
    let end = (last_voiced(audio)? + 6400).min(audio.len());
    if end > WHOLE_MAX {
        return None; // shortcut: past 3 minutes the live text is pasted as is; chunk the re-pass if that matters
    }
    let lang = w.detect(&audio[..end.min(16000 * 30)], langs, true);
    let prompt = format!("{}{terms}", lang.hint);
    let segs = w
        .transcribe(&audio[..end], lang, &prompt, true, None)
        .map_err(|e| log::error!("whisper: {e:#}"))
        .ok()?;
    Some(segs.into_iter().map(|s| s.text).collect())
}

/// How many leading segments are settled: unchanged since the previous pass and ended `HOLD` ago.
/// A window that has grown too long is settled up to its last segment regardless.
fn settled(segs: &[Segment], prev: &[String], secs: f32) -> usize {
    let agreed = segs
        .iter()
        .zip(prev)
        .take_while(|(s, p)| s.text == **p && s.end <= secs - HOLD)
        .count();
    if agreed == 0 && secs > MAX_WINDOW {
        return segs.len().saturating_sub(1).max(1).min(segs.len());
    }
    agreed
}

/// Where to cut the audio after a sentence Whisper says ended at `secs`. Its timestamps are good to a few
/// tenths of a second, which is enough to clip the next word, so cut at the quietest moment around there.
fn quietest_near(audio: &[f32], secs: f32) -> usize {
    let at = (secs * SR) as usize;
    let (from, to) = (at.saturating_sub(8000).min(audio.len()), (at + 4800).min(audio.len()));
    let energy = |f: &[f32]| f.iter().map(|x| x * x).sum::<f32>();
    audio[from..to]
        .chunks(FRAME)
        .enumerate()
        .min_by(|a, b| energy(a.1).total_cmp(&energy(b.1)))
        .map_or(to, |(i, _)| from + i * FRAME + FRAME / 2)
        .min(audio.len())
}

/// End (in samples) of the last 20 ms frame that isn't quiet.
pub fn last_voiced(audio: &[f32]) -> Option<usize> {
    let rms = |f: &[f32]| (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt();
    let i = audio.chunks(FRAME).rposition(|f| rms(f) > QUIET)?;
    Some(((i + 1) * FRAME).min(audio.len()))
}

#[cfg(test)]
#[path = "../tests/stream.rs"]
mod tests;
