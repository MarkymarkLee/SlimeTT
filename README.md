<p align="center"><img src="assets/banner.svg" alt="SlimeTT — speech-to-text that stays on your Mac" width="820"></p>

# SlimeTT (STT)

SlimeTT is a dictation app for macOS. Tap a hotkey, talk, tap again, and the text is pasted into whatever app you were typing in. You choose the languages you speak; English mixed with Traditional Chinese in one sentence works.

Speech recognition is [Whisper](https://github.com/openai/whisper), running inside the app on your Mac's GPU. Nothing you say leaves the machine.

<p align="center"><img src="assets/popup.png" alt="The SlimeTT popup while dictating" width="640"></p>

## What it does

- **Live text.** Your words appear in a small floating popup as you speak. When you stop, the whole recording is transcribed once more in one piece, which is more accurate than the live preview, and that is what gets pasted.
- **Your languages.** Pick the ones you speak from 16; SlimeTT only writes in those. Chinese comes out in the script you chose, Traditional or Simplified.
- **Long recordings.** `stt transcribe meeting.m4a -o meeting.txt` writes out a whole meeting from the command line.
- **Cleanup (optional).** After you stop, a language model adds punctuation, applies spoken corrections ("八點，不對，九點"), and writes numbers as digits. It uses Apple's on-device model, or any OpenAI-compatible server you point it at.
- **Edit before pasting.** The cursor sits at the end of the text, so Backspace and typing work straight away.
- **Learns your words.** Fix a misheard name in the popup and SlimeTT remembers the swap once it looks like a real mishearing rather than a one-off edit.
- **Stays out of your clipboard history.** Pastes are flagged as temporary, so clipboard managers skip them, and your previous copy is put back.

## Requirements

- A Mac with Apple Silicon
- macOS 14 or later
- For the built-in cleanup: macOS 26 with Apple Intelligence turned on. Without it, dictation still works and cleanup is skipped, or you can use your own endpoint.

## Install

**[Download SlimeTT 0.1.0](https://slimett.markpclee.dev/download/SlimeTT-0.1.0-arm64.zip)** (17 MB, Apple Silicon, macOS 14 or later), or see [Releases](https://github.com/MarkymarkLee/SlimeTT/releases).

SlimeTT isn't notarized by Apple yet, so macOS blocks it the first time you open it. Unzip it, drag it into Applications and open it, click **Done** on the warning, then go to **System Settings → Privacy & Security** and click **Open Anyway**. Or run this once after moving it to Applications:

```sh
xattr -dr com.apple.quarantine /Applications/SlimeTT.app
```

### Build from source

You need [Rust](https://rustup.rs), the Xcode command line tools (`xcode-select --install`) and CMake (`brew install cmake`), which builds whisper.cpp.

```sh
git clone https://github.com/MarkymarkLee/SlimeTT.git
cd SlimeTT
./bundle.sh --install
```

This builds `SlimeTT.app`, signs it with a local certificate it creates on first run, copies it to `/Applications` and launches it. Use `./bundle.sh` without `--install` to build only; the app is left in `target/release/SlimeTT.app`.

On first launch a short setup:

1. Asks for **Microphone** access, so it can hear you, and **Accessibility** access, so the hotkey works in every app and the text can be pasted at your cursor. It restarts itself once after you grant the second.
2. Asks which languages you speak.
3. Lets you pick a speech model. The recommended one, Whisper large-v3-turbo, is a 574 MB download; there is a 190 MB one for older Macs and larger ones for more accuracy. Models are kept in `~/Library/Application Support/stt/models/`.

## Using it

| Do this | What happens |
|---|---|
| Tap **Right Option** (the default hotkey) | The popup opens and recording starts |
| Tap the hotkey again, or press **Enter** | Recording stops, the text is finalized, cleaned up and pasted |
| **Shift+Enter** | New line in the popup |
| **Esc** | Cancel, nothing is pasted |
| Say "undo" / "復原" | Removes the last thing you said |
| Say "clear" / "清除" | Empties the popup |

While the text is being finalized, the slime picks up a pencil.

Settings are in the menu bar (the slime icon): hotkeys, microphone, languages, speech model, cleanup provider, and your vocabulary list.

### Transcribing a recording

The app's binary is also a command line tool. Link it somewhere on your `PATH` once:

```sh
ln -s /Applications/SlimeTT.app/Contents/MacOS/stt /usr/local/bin/stt
```

```sh
stt transcribe meeting.m4a -o meeting.txt            # timestamps on each line
nohup stt transcribe meeting.m4a -o meeting.txt &    # a long one, left running in the background
stt help                                             # all options
```

It uses the languages and model from the app's settings (`--lang en,zh-TW` and `--model turbo` override them). WAV files are read directly; other formats need [ffmpeg](https://ffmpeg.org).

## Privacy

- Audio is processed on your Mac and is never saved or uploaded.
- The only network use is downloading speech models from the [whisper.cpp model repository](https://huggingface.co/ggerganov/whisper.cpp), and the cleanup endpoint if you configure a remote one. The default cleanup (Apple's on-device model) stays local.
- Settings, vocabulary and models live in `~/Library/Application Support/stt/`. A crash log, if there is one, is at `~/Library/Logs/stt.log`.

## Development

```sh
tests/check.sh                   # everything below in one go: format check, lints, unit tests
cargo test                       # unit tests only
cargo clippy --all-targets       # lints; the tree is kept warning-free
cargo fmt                        # formatting (see rustfmt.toml)
target/release/stt simulate clip.wav   # live dictation on a recording, no microphone: the preview and the pasted text
```

Layout check without touching the screen: the app can render its own popup to an image and exit.

```sh
STT_SHOT=/tmp/popup.bmp target/debug/stt
```

Set `STT_SHOT_MOOD` to `write`, `error` or `status` for the popup's other states, or `STT_SHOT_VIEW` to a Settings page (`general`, `languages`, `speech`, `cleanup`, `vocabulary`, `permissions`) or a setup step (`setup0` to `setup3`) to render that instead.

- `src/` — the app: `main.rs` (popup and flow), `ui.rs` (Settings and setup), `engine.rs` (microphone → text), `stream.rs` (live streaming and the final pass), `asr.rs` (Whisper, models, languages), `cli.rs` (`stt transcribe`), `llm.rs` (cleanup), `vocab.rs` (learned words), `macos.rs` (system glue), `theme.rs` (Catppuccin Mocha colours).
- `assets/` — the slime icon, the cleanup prompts, README images.
- `tests/` — the unit tests, one file per source module (`text`, `vocab`, `stream`, `macos`, `blob`), and `check.sh`. Each file is compiled as part of its module, so it can test private functions.

## Credits and licence

SlimeTT is released under the [MIT licence](LICENSE).

It builds on [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT) through [whisper-rs](https://codeberg.org/tazz4843/whisper-rs) for speech recognition, [egui](https://github.com/emilk/egui) for the interface, and the [Catppuccin](https://catppuccin.com) Mocha palette. The speech models are downloaded separately and carry their own licences.
