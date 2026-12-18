# Spike S8: call capture

> Status: **provisional GO**. On the Mac, the call track and echo cancellation pass a real acoustic test
> (speech played through the laptop speakers) and a simulation. The pass test itself, a Teams call on
> speakers and on headphones, is still to run on the Mac and on the Windows laptop: see
> [The call test](#the-call-test-needs-a-person-and-a-real-teams-call). Recorded 2026-12-18.
> Plan: [`next-phase-spikes.md`](next-phase-spikes.md#s8-call-capture-deferred-to-p4).
> Prototype: `app/src-tauri/src/call_capture/`, compiled only with the dev-only Cargo feature
> `call-capture-spike`. Without that feature nothing of it is built, and recording is unchanged.
> Bench and probe: `spikes/s8-call-capture/`.

## Question

Can Folio capture the other side of an online call (Teams, Zoom, Meet) as well as the microphone,
without echo or duplicated text?

**Pass:** a Teams call on laptop speakers, and again on headphones, gives the other party's words once,
and our own words never twice.

## Verdict so far

| Criterion | Mac | Windows |
|---|---|---|
| The call's audio is captured, in step with the microphone | **Pass.** A tap self-test and a 3.3-minute acoustic run | Builds (cross-compiled); laptop run to do |
| The other side's words appear once, on speakers | **Pass (acoustic):** 1.2% of their words were duplicated with echo cancellation, against 98% without it | Laptop run to do |
| The other side's words appear once, on headphones | Simulated pass (0.8%); Teams run to do | Laptop run to do |
| Your own words never appear twice | Simulated pass, including your voice coming back on the call when the other side's echo cancelling misses it (171 words twice → 6–14 with de-duplication) | Laptop run to do |
| A real Teams call | To do (steps below) | To do (steps below) |

The approach works. Two separate tracks, kept in step by the microphone's clock, give clean
"You" / "Other side" labels without diarization, and WebRTC's echo canceller (AEC3) removes the call's
echo from the microphone when it plays on speakers. Text de-duplication alone isn't enough: it still
left 16% of the other side's words duplicated in the acoustic run. It stays as a cheap backstop.

## What was built

All in `app/src-tauri/src/call_capture/`, behind the Cargo feature `call-capture-spike`. The
recorder's hooks are a few `#[cfg(feature = "call-capture-spike")]` lines in `recorder.rs`.

- **Two tracks, clocked by the microphone** (`mod.rs`, `align.rs`).
  - The microphone stays `<recording>.wav`. The call goes to `<recording>.call.wav`, 16 kHz mono.
  - Each microphone sample written has exactly one call sample beside it. That sample comes from what
    the loopback delivered, or is silence when it delivered nothing.
  - So the two files are always the same length, through silence, pauses, device gaps and picking a
    recording up again.
  - A small jitter buffer keeps the call track's lag under 40 ms. It trims only when the lag stayed
    above that for a whole 2-second window, so a recorder that stalls and catches up loses nothing.
  - Meetily mixes the two before transcribing, and lost who said what, with ±60 ms drift (its issues
    #642 and #851, as the PRD records). Sokki left a microphone
    restart unfilled, and the echo then came 40 ms before its reference, which AEC3 can't remove
    (`feynnon/sokki@3b700d1:docs/research/speaker-echo-2026-11.md#L22-L26`).
- **macOS: a global process tap** (`macos_tap.rs`).
  - It taps everything the Mac plays except Folio (`CATapDescription
    initMonoGlobalTapButExcludeProcesses`), in a private aggregate device.
  - cpal opens it like a microphone: cpal 0.18 sees the private aggregate device by its UID. An IO proc
    of our own is a fallback.
  - No Swift helper, and no new crates: `objc2-core-audio` already gives the tap API.
  - Because the tap is global, there's no output to follow when the user switches to headphones.
- **Windows: endpoint loopback of the output in use** (`windows_loopback.rs`).
  - It uses the default output, unless no other app has an active session on it and another output has
    one; it prefers a call app's.
  - It checks every 2 s, and switches after two checks agree (Anarlog's rule,
    `fastrepl/anarlog@2fab7ca:crates/audio-actual/src/speaker/windows.rs#L394-L435`).
  - cpal opens a capture stream on the render endpoint with `AUDCLNT_STREAMFLAGS_LOOPBACK`.
- **Echo cancellation** (`echo.rs`).
  - It uses sonora 0.3.0, a pure-Rust port of WebRTC AEC3 (BSD-3-Clause, no build script), as Sokki
    does.
  - It cleans the microphone live, 10 ms at a time, with the call track as the reference, before the
    microphone is written.
  - The microphone is held back 100 ms, so the reference always leads. AEC3 can't remove an echo that
    comes before its reference; Sokki holds it back 150 ms
    (`feynnon/sokki@3b700d1:crates/meeting-core/src/aec.rs#L1-L108`).
  - It runs only when the output isn't headphones. On macOS that's judged by transport type and the
    built-in jack's data source; on Windows by the endpoint's form factor or name.
  - The raw microphone is kept as `.mic-raw.wav` for the spike's measurements only.
- **Text de-duplication** (`dedup.rs`), at Stop.
  - A microphone word that matches a call word 0.3 s earlier to 1.0 s later is speaker echo.
  - A call word 0.3–2.0 s after the same microphone word is the user's own voice coming back.
  - Only runs of two or more are removed, like Anarlog's
    (`fastrepl/anarlog@2fab7ca:crates/listener2-core/src/batch/bleed.rs#L5-L10`), plus one misheard
    word between two removed ones.
- **Labels.** The microphone is "You". The call is "Other side", or "Other side 1", "Other side 2"…
  when speakers were asked for, diarizing the call track alone. These are the transcript's speaker ids,
  so the app shows them unchanged.
- **The call is transcribed at Stop**, with the file pipeline (Parakeet in ~15 s pieces). The two
  tracks' words are interleaved by time, split where either side pauses for 0.8 s.
- **Health checks** (`mod.rs`).
  - A dead-tap watch reopens the capture after exact zeros while something plays (Sokki's,
    `feynnon/sokki@3b700d1:src-tauri/src/meeting/system_tap.rs#L687-L726`). It now waits 10 s, then
    backs off to 5 minutes.
  - The arrival rate is measured. A Bluetooth headset in call mode can make a tap deliver 16 kHz while
    it reports 48 kHz (`feynnon/sokki@3b700d1:src-tauri/src/meeting/rate.rs#L1-L20`).
  - What the spike saw goes to `<recording>.call.json`.
- **Spike-only switches.**
  - `FOLIO_CALL_CAPTURE=0` turns call capture off.
  - `FOLIO_CALL_AEC=0` turns echo cancellation off.
  - `FOLIO_CALL_TAP_IOPROC=1` reads the tap with our own IO proc.
  - `FOLIO_CALL_TAP_SUBDEVICE=1` adds the output as the aggregate's clock, as Sokki does.
  - Launch hooks raise the permission prompts (`FOLIO_CALL_CAPTURE_ASK`), run a silent tap self-test
    (`FOLIO_CALL_CAPTURE_SELFTEST`), and drive start and stop from a file (`FOLIO_CALL_CAPTURE_CONTROL`),
    so an unattended test needs no keystrokes and no Accessibility.

## Prior art

Read from source on GitHub, never built or run:
- Sokki `feynnon/sokki@3b700d1` (meeting code MIT; its autocorrect crates and `mobile/` are GPL-3.0
  and were not read for reuse);
- Anarlog `fastrepl/anarlog@2fab7ca` (MIT outside `enterprise/`);
- OpenWhispr `OpenWhispr/openwhispr@34ff0ff` (MIT).

Nothing was copied; the prototype is written from scratch.

- **macOS.** All three use the same sequence: `CATapDescription`, `AudioHardwareCreateProcessTap`, a
  private aggregate device with a tap list, then an IO proc. All declare `NSAudioCaptureUsageDescription`.
  - Sokki taps the whole Mac minus itself, with the output as the aggregate's main sub-device
    (`feynnon/sokki@3b700d1:src-tauri/swift/system_audio_tap.swift#L78-L134`).
  - Anarlog taps the call app and its child processes, falling back to the whole Mac
    (`tools/meeting-capture`).
  - Sokki and Anarlog have no check for a refused permission: it shows up as silence. OpenWhispr infers
    it from the error that creating the tap returns.
- **Windows.** Anarlog (#7590) and OpenWhispr (#2233, #3624) both dropped process loopback because new
  Teams gives all-zero buffers on it.
  - Anarlog follows the endpoint in use.
  - OpenWhispr loops back every active endpoint and mixes them on a QueryPerformanceCounter timeline
    (`OpenWhispr/openwhispr@34ff0ff:resources/windows-system-audio-helper.c`).
  - OpenWhispr #3624 found that with a Bluetooth headset's microphone open, Windows 11 moves the call to
    a hidden Hands-Free render endpoint that `EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)` omits.
    That is a risk for Folio's headphones test (see Risks).
- **Echo.**
  - Sokki: sonora AEC3 at 16 kHz with a 150 ms lead
    (`feynnon/sokki@3b700d1:crates/meeting-core/src/aec.rs#L1-L108`); 97–98% of the user's words
    unchanged on three real calls. It doesn't check for headphones.
  - Anarlog: an ONNX DTLN-style model, skipped when every output is headphones (#7273).
  - OpenWhispr: AEC3 in a C++ helper. It is now opt-in, because it cut the user's own voice on
    headphones (#1025, #2492).
  - None of the three publishes a CPU cost.
- **De-duplication.**
  - OpenWhispr: token coverage or LCS ≥ 0.6 against call lines within 6 s
    (`OpenWhispr/openwhispr@34ff0ff:src/helpers/transcriptText.js#L1-L13`).
  - Sokki: time-aligned token LCS, cutting runs of 4 or more
    (`feynnon/sokki@3b700d1:crates/meeting-core/src/dedup.rs#L9-L69`).
  - Anarlog: 2 or more consecutive identical words within 1 s (PR #8413).

## Results

### Simulation: no sound played (`echo_bench`)

A 187 s conversation built from bench clips.
- **"You":** AMI distant-microphone clips, 250 words.
- **"The other side":** Earnings-22 call clips, 256 words.
- **Turns:** 30 turns alternate, and 7 of them start a second before the previous one ends.
- **The echo:** the microphone gets the call through a simulated speaker and room: a delay, mild
  clipping, and a 250 ms decaying tail.
- **Transcription:** every variant is transcribed with Folio's own pipeline (Parakeet TDT 0.6B v2).
  Words are placed by time.
- **"Echo"** counts microphone words while only the other side talks, as a share of their words.
- **"Own WER"** is the microphone's word error rate against what "you" said, double talk included.
- The call track's WER is 15.6%.

| Condition | Variant | Echo words | Echo % | Own WER % | Own words twice | Removed (mic / call) |
|---|---|---|---|---|---|---|
| headphones | raw | 2 | 0.8 | 24.8 | 0 | 0 / 0 |
| headphones | AEC | 3 | 1.2 | 22.4 | 0 | 0 / 0 |
| speakers −10 dB, 40 ms | raw | 210 | 82.0 | 27.6 | 0 | |
| speakers −10 dB, 40 ms | raw + dedup | 17 | 6.6 | 27.6 | 0 | 194 / 0 |
| speakers −10 dB, 40 ms | AEC | 2 | 0.8 | 25.6 | 0 | |
| speakers −10 dB, 40 ms | AEC + dedup | 2 | 0.8 | 25.6 | 0 | 0 / 0 |
| speakers 0 dB, 40 ms | raw | 206 | 80.5 | 32.0 | 0 | |
| speakers 0 dB, 40 ms | raw + dedup | 15 | 5.9 | 29.2 | 0 | 205 / 0 |
| speakers 0 dB, 40 ms | AEC | 1 | 0.4 | 27.6 | 0 | |
| speakers −10 dB, 150 ms | raw | 221 | 86.3 | 33.2 | 0 | |
| speakers −10 dB, 150 ms | raw + dedup | 20 | 7.8 | 32.4 | 0 | 204 / 0 |
| speakers −10 dB, 150 ms | AEC | 1 | 0.4 | 24.8 | 0 | |
| speakers, own voice returns 0.45 s later at −12 dB | raw | 212 | 82.8 | 26.4 | 171 | |
| speakers, own voice returns | raw + dedup | 25 | 9.8 | 27.2 | 6 | 190 / 172 |
| speakers, own voice returns | AEC | 1 | 0.4 | 25.6 | 171 | |
| speakers, own voice returns | AEC + dedup | 0 | 0.0 | 26.4 | 14 | 3 / 161 |

AEC3's own figures: ERLE 11.7–13.7 dB, and delay estimates of 36 ms and 148 ms for the simulated 40 ms
and 150 ms delays. With headphones (no echo), AEC did no harm: own WER 22.4% against 24.8% raw.

### Acoustic run on the Mac: speech through the laptop speakers

The spike Folio recorded through its control file, unattended. The conditions:
- **Output:** MacBook Pro speakers at 50% volume; built-in microphone.
- **The call:** `far.wav`, played by a process the tap captured.
- **"You":** `near.wav`, played by a second process the tap was told to leave out
  (`FOLIO_CALL_TAP_EXCLUDE_FILE`), through the same speakers.
- **The conversation:** the same as the simulation, 3.3 minutes long.
- The recordings were scored, then deleted.

| Variant | Echo words | Echo % | Own WER % | Removed (mic / call) |
|---|---|---|---|---|
| raw microphone | 250 | 97.7 | 40.8 | |
| raw + dedup | 40 | 15.6 | 40.0 | 215 / 2 |
| **as recorded (AEC3 live)** | **3** | **1.2** | **28.8** | |
| as recorded + dedup | 3 | 1.2 | 28.8 | 0 / 0 |

- **Call track.** It lined up with the call audio at correlation 0.97, and its WER was 13.7%. It
  received 195.4 s of call audio, plus 4.9 s of silence padding.
- **Level.** At the microphone, the call was 1.8 dB louder than "you". After AEC it was 7.2 dB quieter.
- **AEC3.** It found a delay of 136 ms (the 100 ms lead plus the real path) and reported 6.2 dB ERLE.
- **Transcript.** It interleaves 18 "You" turns and 15 "Other side" turns, in order.
- **The dead-tap watch misfired.** At its original 3 s limit, it reopened the tap 11 times during the
  call's own silences: a player, like a call app, can play true digital silence. It cost padding but no
  words. It now waits 10 s and backs off to 5 minutes.

### Tap self-test (silent)

Folio played a 17.4 s speech clip into a tap of itself that kept the sound off the speakers:
- the tap gave it back at correlation 0.986, level 0.985 and lag 0.1 ms;
- callbacks came every 10.67 ms (p99 10.8 ms) at 48 kHz mono, read through cpal;
- the macOS system-audio permission read as granted after the user allowed it.

### CPU

| Work | Mac (M5 Pro) | Modest Windows laptop |
|---|---|---|
| AEC3, 16 kHz mono, optimised | 0.33–0.47% of one core (bench) | To do: the laptop's `.call.json` gives it (`aec.cpu_ms_per_audio_s` ÷ 10 = % of one core) |
| AEC3, unoptimised (dev build) | 22% of one core | n/a: dev builds now optimise sonora |
| De-duplication at Stop | negligible (two word lists) | negligible |
| Transcribing the call track at Stop | 17.0 s for 187 s (4 threads) | At S1's Windows runner RTF of 0.158, a 60-minute call adds about 9.5 minutes at Stop |

That last row is why the real build must decode the call track live, in the recorder's decode queue
beside the microphone's record. Waiting until Stop is fine for a spike, but not for an hour-long
meeting on a modest laptop. Live, it adds about the same decode load again as the microphone (S1:
decoder busy 13% on the Windows runner).

## Risks and open questions

1. **Windows, Bluetooth headsets.** With the headset's microphone open, Windows 11 can move the call to
   a hidden Hands-Free endpoint that `EnumAudioEndpoints` omits (OpenWhispr #3624). Then the call track
   would be silent on headphones. The laptop test's headphones run will show it: `source.outputs`, and
   `zero_callbacks` near `callbacks`. If it happens, the fix is OpenWhispr's: loop back the default
   communications endpoint too, or every active endpoint, mixed.
2. **macOS, Bluetooth in call mode.** The tap can deliver 16 kHz while it reports 48 kHz. The prototype
   now measures the arrival rate and resamples from it. This is untested: it needs AirPods in a Teams
   call.
3. **Detecting a dead tap without false alarms.** Exact zeros while something plays is ambiguous,
   because apps play digital silence. The 10 s back-off is a compromise. A UI warning ("Folio can't hear
   the call") is safer than silent rebuilds.
4. **Wrongly judging the output.**
   - Speakers taken for headphones: no AEC, and de-duplication alone left 6–16% duplicated.
   - Headphones taken for speakers: AEC runs with no echo to remove, and did no harm in the simulation.
   - Realtek drivers that expose one "Speakers/Headphones" endpoint may report speakers with headphones
     plugged in. That costs CPU, not words.
5. **Permission.** macOS gives no public way to ask about the system-audio permission. TCC's private
   preflight read "not decided" until Folio was relaunched. A refused permission shows up as a silent
   call track, so the UI must explain it and watch for it.
6. **Everything the Mac plays is recorded.** That includes notification sounds and music. That's fine
   for calls, but the consent wording must say so. Tapping only the call app (Anarlog's per-app tap) is
   possible later, but Chrome plays Meet from helper processes.
7. **"Delete transcript and audio"** doesn't yet remove `.call.wav`. The real build must, and the
   data-at-rest note must list it.
8. **Pick up again** (Record more): the call track is padded to the microphone's length, so they stay
   in step. Adding to a saved transcript keeps its speakers only for the microphone (`earlier` isn't
   applied to "Other side").

## What changes in the PRD

1. **Phase order: P1 → P4 → P2 → P3.** The user wants online calls recorded now, so call capture moves
   ahead of the notes phases. P4 builds only on P1's live recorder, which is in the app, so nothing in
   P2 or P3 is needed first. P2's spikes stay as they are, and the PRD's "Why this ordering" note
   changes to match.
2. **Call capture (P4) design, decided by this spike:**
   - Two tracks, the microphone and the call, as two 16 kHz mono WAVs of equal length. The microphone's
     sample clock keeps them in step.
   - macOS: a global process tap of everything except Folio. Windows: endpoint loopback of the output in
     use, re-checked every 2 s.
   - Live WebRTC AEC3 (sonora, BSD-3) on the microphone when the output isn't headphones, with the
     microphone held back 100 ms. Word-level de-duplication in both directions as a backstop.
   - The call track is decoded live through the same decode queue as the microphone's record. Call audio
     is clean, so VAD-gating its pieces is safe and saves decode time.
   - Labels "You" and "Other side"; diarize only the call track, when there's more than one remote voice.
   - Health: a call-track silence watch with back-off, and an arrival-rate check.
3. **Assurance pack.**
   - `data-at-rest.md`: a second audio file per recording, and its deletion.
   - `third-party-components.md`: sonora 0.3.0 (BSD-3-Clause).
   - `data-flow.md`: other apps' sound is captured on the device and never leaves it.
   - `dpia-support.md`: everyone on the call must be told it's recorded. Folio records everything the
     computer plays while it does.
4. **Testing decisions:**
   - Add an echo regression: `echo_bench`'s simulated speaker set, with echo words ≤ 2% after AEC.
   - Add a two-track alignment test: equal lengths through pauses, device gaps and picking up again.

## The interface this needs (not built: prototype board and sign-off first)

The spike changed nothing in `app/src/`. A real build needs, for a clickable board first:
- **A call-audio switch on the Record page.** "Also record the call (Teams, Zoom, Meet)". Off or on by
  default is to be decided with users.
- **A permission explanation on macOS, before the system prompt.** What it records (everything the Mac
  plays), and how to turn it on in System Settings if it was refused.
- **"You" and "Other side" speakers**, renameable like any other speaker, with the other side's live
  captions shown too.
- **A warning when the call goes silent** for a long time while a call app plays: "Folio can't hear the
  call".

## Tests to write if this code is kept (to agree first)

All through public interfaces:
- **Aligner:** the call track stays the same length as the microphone through underruns, pauses and
  gaps; it trims a lag that stays above 40 ms; it loses nothing when the recorder stalls and catches up.
- **De-duplication:** it removes a run of echoed microphone words in the lag window, keeps a single
  "yes" both sides say at once, and removes the user's voice returning on the call track.
- **Recorder:** after pause, resume and a device reopen, `<rec>.wav` and `<rec>.call.wav` have equal
  lengths.

## The call test (needs a person and a real Teams call)

The pass test is a Teams call on laptop speakers, then again on headphones. Each time, the other
party's words must appear once, and your own words must never appear twice.

Before each call, ask the other person whether it's all right to record it. Each run takes about 3
minutes.

### On the Mac

1. Tell the session running the spike when you're about to take the call. It brings up the test Folio.
   That build is named Folio, but it records into a scratch library and leaves your own Folio's data
   alone.
2. **Speakers.** Take the call on the laptop's own speakers, with no headphones.
   1. In Folio, choose **Record**, then **Start recording**.
   2. Talk for 2–3 minutes, taking turns. Once or twice, talk over each other for a moment.
   3. Choose **Stop and create transcript**.
3. **What you should see:**
   - Their words appear once, labelled **Other side**.
   - Your words are labelled **You**.
   - No **You** line repeats what they just said.
   - While recording, the live text shows only your microphone. Their words appear after Stop.
4. **Headphones.** Do it again with headphones (wired, or AirPods). You should see the same.
5. Tell the session you're done. It reads the measurements written beside each recording
   (`<recording>.call.json`) and deletes the audio afterwards.

### On the Windows laptop

1. Install `Folio-test-s8-7c20943_x64-setup.exe` over the current Folio.
   - This is a spike build: every recording also records the call audio.
   - Reinstall the normal release when you've finished.
2. **Speakers.** Take a Teams call on the laptop's speakers.
   1. In Folio, choose **Record**, then **Start recording**.
   2. Talk for 2–3 minutes, taking turns and talking over each other once or twice.
   3. Choose **Stop and create transcript**.
3. **What you should see:** the same as on the Mac. Their words appear once as **Other side**, yours as
   **You**, and nothing of theirs is repeated under **You**.
4. **Headphones.** Do it again with headphones on.
   - If you use a Bluetooth headset, say which one, and whether Teams used its microphone. Windows can
     move the call to a hidden "Hands-Free" output that Folio may not see.
   - Optional: change from speakers to headphones in the middle of a call. Folio should follow the
     change within about 4 seconds.
5. **Send back the measurements.** Open `%LOCALAPPDATA%\uk.kindtech.folio\library\recordings\` and send
   the two newest files ending `.call.json`.
   - They hold measurements, device names and app names (for example `ms-teams.exe`). They contain no
     audio and no words.
   - Also say what each transcript showed, or send a screenshot of it.
   - Send the audio files only if the other person agrees.

**If the other side's words are missing:** the `.call.json` shows which output Folio listened to
(`source.outputs`), and whether any sound came through (`source.callbacks`, `source.zero_callbacks`).

## Environment

- Apple M5 Pro (18 cores), 48 GB, macOS 27.2 (26B123). Rust 1.99.1.
- cpal 0.18.2, objc2-core-audio 0.3.2, sonora 0.3.0, sherpa-onnx 2.0.4 (the engine).
- Parakeet TDT 0.6B v2 int8 from `~/folio-bench-models`.
- Bench clips from `~/folio-bench-pack`: AMI SDM and Earnings-22.
- Windows build: cross-compiled on the Mac with cargo-xwin, `--features hardened,call-capture-spike`,
  with the release model-pack key.
- The spike's Mac app was a debug bundle with its own bundle id, `uk.kindtech.folio.s8spike`, so its
  permissions and data stay apart from the user's Folio. It used a scratch library.

## Commands

```sh
# Gate: no network crates, with the feature too (the script now scans it and the S8 spike)
bash scripts/check-no-network.sh

# Type-check both platforms with the feature
(cd app/src-tauri && cargo check --features call-capture-spike)
(cd app/src-tauri && cargo xwin check --target x86_64-pc-windows-msvc --features call-capture-spike)

# Simulation
cd spikes/s8-call-capture && cargo build --release
./target/release/echo_bench --out <dir>                    # table above; echo_bench.json in <dir>

# Acoustic run: export the two players' files, record with the spike app, score
./target/release/echo_bench --export <dir>                 # near.wav, far.wav, turns.json
./target/release/echo_bench --analyse <dir> --mic <rec>.wav --raw <rec>.mic-raw.wav --call <rec>.call.wav

# Mac spike app (dev build, own bundle id, launched by LaunchServices so macOS asks for Folio)
cd app && npm run tauri build -- --debug --bundles app --features call-capture-spike \
  --config '{"identifier":"uk.kindtech.folio.s8spike"}'
codesign --force --deep -s - src-tauri/target/debug/bundle/macos/Folio.app
open -n -g --env KINDTECH_MODELS_DIR=$HOME/folio-bench-models --env KINDTECH_LIBRARY_DIR=<scratch>/library \
  --env FOLIO_CALL_CAPTURE_CONTROL=<scratch>/control --env FOLIO_CALL_TAP_EXCLUDE_FILE=<scratch>/exclude.txt \
  <copy of>/Folio.app --args --hidden
echo start > <scratch>/control/command    # ... then stop; results in <scratch>/control/

# Windows test installer (scripts/build-windows-on-mac.sh, with the feature added)
cd app && VENDOR_PUBKEY_SPKI_PEM="$(cat vendor-public.spki.pem)" \
  npm run tauri build -- --runner cargo-xwin --target x86_64-pc-windows-msvc --features hardened,call-capture-spike
```

An ad-hoc signed app gets a new identity each time it is rebuilt. So after every rebuild, macOS asks
for the microphone and system audio again.

