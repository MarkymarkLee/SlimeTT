//! Command line: `stt transcribe` writes out a whole recording (a meeting, a lecture) without the app's UI.
use crate::{asr, audio, config::Settings, stream::Streamer, text};
use anyhow::{Context, Result, bail};
use std::{io::Write, time::Instant};

const HELP: &str = "SlimeTT command line

  stt transcribe <recording> [-o <file>] [--model <key>] [--lang en,zh-TW] [--no-timestamps]
      Write out a whole recording. Any format ffmpeg reads (wav, m4a, mp3, mp4…); WAV needs no ffmpeg.
      Text goes to <file>, or to the terminal without -o. Languages and model come from the app's settings
      unless given here.
      For a long meeting, leave it running in the background:
          nohup stt transcribe meeting.m4a -o meeting.txt &

  stt simulate <recording>
      Run a recording through live dictation, to check it without a microphone.

  Models: ";

pub fn run(cmd: &str, args: &[String]) -> Result<()> {
    let (mut file, mut out, mut stamps, mut settings) = (None, None, true, Settings::load());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--output" => out = Some(it.next().context("-o needs a file name")?.clone()),
            "--model" => settings.asr_model = it.next().context("--model needs a model key")?.clone(),
            "--lang" => {
                settings.languages = it
                    .next()
                    .context("--lang needs language keys")?
                    .split(',')
                    .map(str::to_string)
                    .collect()
            }
            "--no-timestamps" => stamps = false,
            _ if file.is_none() && !a.starts_with('-') => file = Some(a.clone()),
            _ => bail!("unexpected argument {a:?} (see `stt help`)"),
        }
    }
    let keys: Vec<&str> = asr::CATALOG.iter().map(|m| m.key).collect();
    let (Some(file), false) = (file, cmd.contains("help")) else {
        println!("{HELP}{}", keys.join(", "));
        return Ok(());
    };
    let spec = asr::spec(&settings.asr_model).with_context(|| {
        format!(
            "unknown model {:?}; choose one of {}",
            settings.asr_model,
            keys.join(", ")
        )
    })?;
    let samples = load_audio(&file)?;
    let secs = samples.len() as f32 / 16000.0;
    asr::ensure(spec, &|d, t| {
        eprint!("\rDownloading {}: {} / {} MB", spec.name, d >> 20, t >> 20)
    })?;
    let mut w = asr::Whisper::load(spec)?;
    let langs = asr::chosen(&settings.languages);
    let started = Instant::now();
    let text = if cmd == "simulate" {
        // the same passes the app makes, one per 0.4 s of audio
        let (mut live, mut parts, mut slowest) = (Streamer::default(), Vec::new(), 0.0f32);
        let passes = samples.chunks(6400).len();
        for (i, chunk) in samples.chunks(6400).enumerate() {
            let t = Instant::now();
            live.push(chunk);
            let u = live.pass(&mut w, &langs, "", false);
            slowest = slowest.max(t.elapsed().as_secs_f32());
            if std::env::var_os("STT_TRACE").is_some() {
                // what the popup would show after this pass: newly settled text, then the grey preview
                let at = (i + 1) as f32 * 0.4;
                eprintln!(
                    "{at:5.1}s {:4.0}ms  + {:?}  ~ {}",
                    t.elapsed().as_secs_f32() * 1e3,
                    u.finals,
                    u.provisional
                );
            }
            parts.extend(u.finals);
        }
        let mean = started.elapsed().as_secs_f32() / passes as f32;
        eprintln!(
            "{passes} passes: {:.0} ms each on average, slowest {:.0} ms",
            mean * 1e3,
            slowest * 1e3
        );
        parts.extend(live.pass(&mut w, &langs, "", true).finals);
        let parts: Vec<String> = parts.iter().map(|p| text::tidy(p)).collect();
        text::join(&parts)
    } else {
        // the language of the opening half minute decides for the whole recording
        let lang = w.detect(&samples[..samples.len().min(16000 * 30)], &langs);
        let progress = move |p: i32| eprint!("\r{p:3}% of {:.0} min", secs / 60.0);
        let segs = w.transcribe(&samples, lang, lang.hint, true, Some(Box::new(progress)))?;
        segs.iter()
            .map(|s| {
                let (t, line) = (s.start as u32, text::tidy(&s.text));
                if stamps {
                    format!("[{:02}:{:02}:{:02}] {line}", t / 3600, t / 60 % 60, t % 60)
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    eprintln!("\r{secs:.0} s of audio in {:.1} s", started.elapsed().as_secs_f32());
    match out {
        Some(p) => std::fs::write(&p, text + "\n").with_context(|| format!("write {p}"))?,
        None => writeln!(std::io::stdout(), "{text}")?,
    }
    Ok(())
}

/// Any recording as 16 kHz mono samples: WAV directly, everything else through ffmpeg.
fn load_audio(path: &str) -> Result<Vec<f32>> {
    if path.to_lowercase().ends_with(".wav") {
        let mut r = hound::WavReader::open(path).with_context(|| format!("open {path}"))?;
        let spec = r.spec();
        let all: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
            hound::SampleFormat::Int => {
                let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>()
                    .map(|x| x.map(|v| v as f32 / scale))
                    .collect::<Result<_, _>>()?
            }
        };
        let ch = spec.channels as usize;
        let mono: Vec<f32> = all.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
        return Ok(audio::to_16k(&mono, spec.sample_rate));
    }
    let out = std::process::Command::new("ffmpeg")
        .args([
            "-v", "error", "-i", path, "-f", "f32le", "-ac", "1", "-ar", "16000", "pipe:1",
        ])
        .output()
        .context("this format needs ffmpeg, which wasn't found (brew install ffmpeg), or convert the file to WAV")?;
    if !out.status.success() {
        bail!(
            "ffmpeg couldn't read {path}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}
