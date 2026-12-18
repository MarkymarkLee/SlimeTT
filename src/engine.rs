//! Dictation engine thread: microphone audio -> Whisper -> provisional/final text events.
use crate::{
    asr, audio,
    config::Settings,
    stream::{self, Streamer},
    vocab::Vocab,
};
use anyhow::Result;
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

pub enum Cmd {
    Start,
    /// Stop recording. `true`: also transcribe the whole recording again in one piece (`Event::Whole`).
    Stop(bool),
    Reload(Box<Settings>),
    Quit,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Mic RMS level 0..1 while recording, for the slime.
    Level(f32),
    /// The words after the last settled sentence, as currently heard (gray; replaced by the next one).
    Provisional(String),
    /// A settled sentence.
    Final(String),
    /// Human-readable status (model loading, download progress) or "" when ready.
    Status(String),
    Error(String),
    /// The complete recording transcribed again in one piece; replaces every `Final` of this recording.
    Whole(Vec<String>),
    /// Reply to `Cmd::Stop`: every `Final` for the audio captured so far has been sent.
    Stopped,
}

pub fn spawn(settings: Settings, events: Sender<Event>) -> Sender<Cmd> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || run(settings, rx, events))
        .unwrap();
    tx
}

/// Download (if needed) and load the chosen model. Nothing is fetched before the user has been through
/// setup, where they choose which model that is.
fn load(s: &Settings, events: &Sender<Event>) -> Option<asr::Whisper> {
    if !s.onboarded {
        return None;
    }
    let status = |m: String| {
        events.send(Event::Status(m)).ok();
    };
    let go = || -> Result<asr::Whisper> {
        let spec = asr::spec(&s.asr_model).ok_or_else(|| anyhow::anyhow!("unknown model {}", s.asr_model))?;
        asr::ensure(spec, &|done, total| {
            status(format!(
                "Downloading the speech model: {} / {} MB. Dictation starts when this is done.",
                done >> 20,
                total >> 20
            ))
        })?;
        status("Getting the speech model ready…".into());
        asr::Whisper::load(spec)
    };
    let w = go()
        .map_err(|e| {
            events.send(Event::Error(format!(
                "Couldn't load the speech model, so nothing can be transcribed: {e:#}"
            )))
        })
        .ok();
    status(String::new());
    w
}

/// The user's own words as a line for Whisper's prompt, so it prefers their spelling.
fn terms() -> String {
    let words: Vec<String> = Vocab::load()
        .entries
        .into_iter()
        .filter(|e| !e.pending && !e.write.is_empty())
        .map(|e| e.write)
        .take(40)
        .collect();
    if words.is_empty() {
        String::new()
    } else {
        format!("{}. ", words.join(", "))
    }
}

fn run(mut settings: Settings, rx: Receiver<Cmd>, events: Sender<Event>) {
    let mut whisper = load(&settings, &events);
    let (atx, arx) = mpsc::channel::<Vec<f32>>();
    let mut stream: Option<cpal::Stream> = None;
    let mut live = Streamer::default();
    let mut recording: Vec<f32> = Vec::new(); // everything since Start, for the pass over the whole of it
    let mut langs = asr::chosen(&settings.languages);
    let mut words = String::new();
    let send = |u: crate::stream::Update| {
        for f in u.finals {
            events.send(Event::Final(f)).ok();
        }
        events.send(Event::Provisional(u.provisional)).ok();
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Cmd::Quit) => return,
            Ok(Cmd::Reload(s)) => {
                let need = whisper.is_none() || s.asr_model != settings.asr_model;
                settings = *s;
                langs = asr::chosen(&settings.languages);
                if need {
                    drop(whisper.take()); // free the old model before loading the next
                    whisper = load(&settings, &events);
                }
            }
            Ok(Cmd::Start) => {
                live = Streamer::default();
                recording.clear();
                words = terms();
                while arx.try_recv().is_ok() {}
                match audio::start(&settings.input_device, atx.clone()) {
                    Ok(s) => stream = Some(s),
                    Err(e) => {
                        events
                            .send(Event::Error(format!("Can't use the microphone: {e:#}")))
                            .ok();
                    }
                }
            }
            Ok(Cmd::Stop(whole)) => {
                if stream.take().is_some()
                    && let Some(w) = &mut whisper
                {
                    while let Ok(chunk) = arx.try_recv() {
                        live.push(&chunk);
                        recording.extend_from_slice(&chunk);
                    }
                    match whole.then(|| stream::whole(w, &recording, &langs, &words)).flatten() {
                        Some(text) => {
                            events.send(Event::Provisional(String::new())).ok();
                            events.send(Event::Whole(text)).ok();
                        }
                        None => send(live.pass(w, &langs, &words, true)),
                    }
                    events.send(Event::Level(0.0)).ok();
                }
                events.send(Event::Stopped).ok();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if stream.is_none() {
            continue;
        }
        while let Ok(chunk) = arx.try_recv() {
            let rms = (chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len().max(1) as f32).sqrt();
            events.send(Event::Level((rms * 6.0).min(1.0))).ok();
            live.push(&chunk);
            recording.extend_from_slice(&chunk);
        }
        if live.due()
            && let Some(w) = &mut whisper
        {
            send(live.pass(w, &langs, &words, false));
        }
    }
}
