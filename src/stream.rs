//! Live dictation without splitting the audio on pauses: everything since the last settled sentence is
//! transcribed again every time a little more has been recorded. A sentence is settled once two passes in a
//! row agree on it and it lies a couple of seconds back; its audio is then dropped and its words become
//! context for the next pass, so the window Whisper sees stays short.
use crate::asr::{Language, Segment, Whisper};

const SR: f32 = 16000.0;
/// New audio needed before another pass. A pass takes 0.3–0.5 s, so in practice passes run back to back.
const STEP: usize = 6400;
/// A sentence that two passes agree on is settled once it ended this long ago: Whisper still revises its last words.
const HOLD: f32 = 1.0;
/// Past this it is settled even while passes disagree. They never stop flipping details ("4" / "four"), and
/// until a sentence settles it stays grey and its audio is transcribed again on every pass.
const STALE: f32 = 2.5;
/// Past this the window is settled anyway. Whisper reads 30 s at most.
const MAX_WINDOW: f32 = 24.0;
/// A language decision is reused until this much more audio has arrived (detecting costs half a pass).
const REDETECT: f32 = 5.0;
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
                let l = w.detect(&self.audio[..end], langs);
                self.lang = Some((l, secs));
                l
            }
        };
        let prompt = format!("{}{terms}{}", lang.hint, self.tail);
        let segs = w
            .transcribe(&self.audio[..end], lang, &prompt, false, None)
            .map_err(|e| log::error!("whisper: {e:#}"))
            .unwrap_or_default();
        if segs.is_empty() && !self.prev.is_empty() {
            // Whisper now and then returns nothing for audio it wrote out a moment ago: keep what was heard
            let held = std::mem::take(&mut self.prev);
            if !last {
                self.prev = held;
                return Update {
                    finals: Vec::new(),
                    provisional: crate::text::join(&self.prev),
                };
            }
            self.audio.clear();
            self.passed = 0;
            return Update {
                finals: held,
                provisional: String::new(),
            };
        }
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
        // a settled sentence can still open with words that were already settled (audio shared by two
        // windows, or Whisper echoing its context): drop that overlap
        let mut said = self.tail.clone();
        for t in &mut texts {
            *t = without_echo(&said, t);
            said.push_str(t);
            said.push(' ');
        }
        texts.retain(|t| !t.is_empty());
        for t in &texts {
            self.tail.push_str(t);
            self.tail.push(' ');
        }
        let over = self.tail.chars().count().saturating_sub(TAIL_CHARS);
        self.tail = self.tail.chars().skip(over).collect();
        Update {
            finals: texts,
            provisional: without_echo(&self.tail, &crate::text::join(&self.prev)),
        }
    }
}

/// How many leading segments are settled: ended `HOLD` ago and worded as in the previous pass, or ended
/// `STALE` ago. A window that has grown too long is settled up to its last segment regardless.
fn settled(segs: &[Segment], prev: &[String], secs: f32) -> usize {
    let n = segs
        .iter()
        .enumerate()
        .take_while(|(i, s)| {
            let agreed = prev.get(*i).is_some_and(|p| words(p).eq(words(&s.text)));
            s.end <= secs - STALE || (agreed && s.end <= secs - HOLD)
        })
        .count();
    if n == 0 && secs > MAX_WINDOW {
        return segs.len().saturating_sub(1).max(1).min(segs.len());
    }
    n
}

/// The words of `s` without case or punctuation, for comparing two hearings of the same audio.
fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
}

/// `text` without the words at its start that repeat the end of `said` (compared without case or punctuation).
fn without_echo(said: &str, text: &str) -> String {
    let key = |w: &str| {
        w.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase()
    };
    let split = |s: &str| -> Vec<(usize, String)> {
        // Chinese has no spaces: every character there is a word of its own
        let mut out: Vec<(usize, String)> = Vec::new();
        let mut gap = true;
        for (i, c) in s.char_indices() {
            let cjk = ('\u{4e00}'..='\u{9fff}').contains(&c);
            if c.is_whitespace() {
                gap = true;
            } else if gap
                || cjk
                || out
                    .last()
                    .is_some_and(|(j, _)| ('\u{4e00}'..='\u{9fff}').contains(&s[*j..].chars().next().unwrap()))
            {
                out.push((i, c.to_string()));
                gap = false;
            } else if let Some(last) = out.last_mut() {
                last.1.push(c);
            }
        }
        out.into_iter()
            .map(|(i, w)| (i, key(&w)))
            .filter(|(_, w)| !w.is_empty())
            .collect()
    };
    let (a, b) = (split(said), split(text));
    let n = (1..=a.len().min(b.len()))
        .rev()
        .find(|&n| a[a.len() - n..].iter().map(|w| &w.1).eq(b[..n].iter().map(|w| &w.1)));
    match n {
        Some(n) if n == b.len() => String::new(),
        Some(n) => text[b[n].0..].to_string(),
        None => text.to_string(),
    }
}

/// Where to cut the audio after a sentence Whisper says ended at `secs`. Its timestamps are good to a few
/// tenths of a second, which is enough to clip the next word, so cut at the quietest moment around there.
fn quietest_near(audio: &[f32], secs: f32) -> usize {
    let at = (secs * SR) as usize;
    // a cut that comes early only repeats a word, which `without_echo` removes; one that comes late loses the
    // start of the next sentence for good. So look further back than ahead.
    let (from, to) = (at.saturating_sub(6400).min(audio.len()), (at + 4000).min(audio.len()));
    let energy = |f: &[f32]| f.iter().map(|x| x * x).sum::<f32>();
    audio[from..to]
        .chunks(FRAME)
        .enumerate()
        .min_by(|a, b| energy(a.1).total_cmp(&energy(b.1)))
        .map_or(to, |(i, _)| from + i * FRAME + FRAME / 2)
        .min(audio.len())
}

/// End (in samples) of the last 20 ms frame that isn't quiet.
fn last_voiced(audio: &[f32]) -> Option<usize> {
    let rms = |f: &[f32]| (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt();
    let i = audio.chunks(FRAME).rposition(|f| rms(f) > QUIET)?;
    Some(((i + 1) * FRAME).min(audio.len()))
}

#[cfg(test)]
#[path = "../tests/stream.rs"]
mod tests;
