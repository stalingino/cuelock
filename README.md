# Cuelock

Subtitles that follow whatever your computer or Android phone is playing.

Tell Cuelock what you are watching. It finds the subtitles, listens to the sound to work out where you are, and floats the right line over the video. Pause, skip, or let the next episode start, and it keeps up. It works with any player, including browsers, because it only needs to hear the audio.

## Install

**macOS** (14.6 or later) and **Linux** (x64):

```sh
curl -fsSL https://raw.githubusercontent.com/stalingino/cuelock/main/install.sh | sh
```

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/stalingino/cuelock/main/install.ps1 | iex
```

**Android** (10 or later, 64-bit ARM): open `Cuelock-android-arm64.apk` from [Releases](https://github.com/stalingino/cuelock/releases) on your phone and allow the install. See [Android](#android).

You need no account, API key or audio driver. The speech model (670 MB) downloads once, the first time you press Start, and a small one for telling voices apart (27 MB) follows in the background. macOS then asks to let Cuelock record system audio; after allowing it, press Stop and Start if nothing happens.

You can also download from [Releases](https://github.com/stalingino/cuelock/releases). The builds are not signed with a paid certificate, so a browser download triggers a warning on macOS (System Settings > Privacy & Security > Open Anyway) and Windows (More info > Run anyway).

## Use

1. Type a title: `Severance S2E3`, `Inception 2010`, or just `Severance` to have the episode worked out for you. Shows numbered straight through work too: `Bleach S01E115` is understood as S06E06.
2. Press Start and play your video.
3. After about ten seconds of dialogue, the subtitles lock on.

Until then you see live captions, straight from the speech model. **Steady** captions show a word once it is settled and never change it, about two seconds late; **Fast** ones show it at once and correct it. You can switch while it runs, or turn them off. Each voice gets its own colour, which you can also turn off. If subtitles feel early or late, use the Timing buttons, or Alt+Shift+Period (earlier) and Alt+Shift+Comma (later). Closing the window leaves the subtitles running; click Cuelock in the Dock (macOS) or tray (Windows) to get the settings back. On Linux, closing the window quits.

There is also a `cuelock` command-line tool in Releases that prints the subtitles in a terminal.

## Android

Cuelock draws a subtitle box over your other apps. Drag it to move it; tap it for timing, text size and Stop. It asks for permission to display over other apps and to record audio. Pick what it listens to:

- **This phone's audio** works with apps that allow it. Some apps, such as Netflix, block it, and Android gives other apps no way around that. So did Chrome, and browsers built on it, before version 150. Kiwi is discontinued and always will. Firefox and current Chrome work. Otherwise use the microphone. Cuelock tells you when an app is blocking it. (The phone maker's own live captions can hear them because they are part of the system.) Android shows its screen-sharing prompt for this, but Cuelock only takes the sound.
- **Microphone** works with anything playing out loud, including blocked apps and a TV across the room.

It uses about 1 GB of memory while running, so older phones may struggle.

## How it works

```
system audio ─► speech model ─► heard words + times ─┐
                                                     ├─► position ─► clock ─► overlay
title ─► subtitle files for this and next episodes ──┘
```

- **Matching.** Each heard word votes for "subtitle time minus audio time", weighted by how rare the word is. Misheard words scatter; the true position collects many votes at one offset. A lock needs a clear win over every other position in every loaded episode.
- **Tracking.** A clock runs between checks, which happen every four seconds. It handles pauses (players go fully silent), jumps, faster playback, and files timed for another frame rate.
- **Episodes.** The next two episodes load in the background and compete in the same vote. If dialogue starts matching the next one, Cuelock switches. A "previously on" recap counts as the new episode.
- **Speaker colours.** A small network turns a second or more of each line into a voice fingerprint; similar fingerprints share a colour. A line gets its colour once and keeps it. The number of voices is open. There are eight colours, so with a larger cast, the voice silent for longest passes its colour on.
- **Speech models.** [Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) for English, [v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) for 24 other European languages, chosen for their accurate word timings, and Whisper Small for the rest. The compact v3 sometimes returns nothing for clear speech, so Cuelock retries; expect some gaps in live captions in those languages. Both run on the CPU through [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx).

## Accuracy

Measured with `crates/engine/examples/replay.rs` on LibriSpeech test-clean: real speakers over a synthetic music bed and noise, against subtitles with 15% of words removed and timing jitter added.

| | |
|---|---|
| Time to lock, from a cold start, jump or episode change | 7 to 11 s of audio |
| Resume after a pause | immediate |
| Typical position error once locked | about 0.1 s (0.2 s in the worst clip) |
| False locks in 200 s of unrelated speech | 0 |

This is read speech. Films with shouting, overlap and loud effects will take longer.

## Limits

- With the microphone, a pause is only noticed when expected dialogue goes missing, so a line or two may still appear after you pause.
- **Languages outside Parakeet's 25, such as Hindi and Tamil, are experimental.** Matching needs subtitles in the spoken language, and those are often missing. Cuelock then translates the speech to English to match English subtitles, which failed to hold sync in testing.
- When you read a different language than you hear, the two files are lined up by timing. Loosely timed translations can be off by a moment.
- Speaker colours are a guess. On TV recordings with labelled speakers (2 to 10 people), 95% of speech got the right colour from its first second, 93% with music underneath. A voice's first line, very short lines, people talking over each other, shouting and disguised voices do worse. Cuelock cannot know names. Speakers are found by sound, so a line's colour appears about a second after the line does. A new voice needs up to three seconds.
- Subtitles come from what volunteers upload, so some shows have gaps. Where there is no file, you get live captions only.
- Stretches without dialogue give it nothing to check. After a skip it waits for the next few lines.
- On Linux the overlay needs X11, or a Wayland desktop that allows windows to stay on top.

## Privacy

Audio is processed on your computer and is never saved or sent. Cuelock contacts Cinemeta and the OpenSubtitles add-on (both run by Stremio) with the title you search for, the subtitle host to download files, and Hugging Face to fetch the speech models. Subtitles are cached on your computer.

## Build

Needs Rust and Node 22. On Linux, also install the packages listed in `.github/workflows/build.yml`.

```sh
cargo test                      # matching, tracking and simulated playback
cargo run --release -p cuelock-engine -- "Severance S1E1"
cd app && npm ci && npx tauri build
cd android && ./gradlew assembleRelease   # also needs the Android SDK and cargo-ndk
```

| Folder | |
|---|---|
| `crates/core` | Matching and tracking. No audio or network, fully testable. |
| `crates/engine` | Audio capture, speech, subtitle lookup, command-line tool. |
| `app` | Desktop app (Tauri). |
| `android`, `crates/android` | Android app (Kotlin) and its bindings to the engine. |

Pushing a tag like `v0.1.0` builds every platform and publishes a release.

## Credits

Code is [MIT](LICENSE). Parakeet TDT 0.6B v2 and v3 are by NVIDIA, licensed CC BY 4.0. Whisper is by OpenAI, MIT. The voice model is by [WeSpeaker](https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM), CC BY 4.0. Subtitles come from the OpenSubtitles community and belong to their authors.
