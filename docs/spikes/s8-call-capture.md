# Spike S8: call capture

> Status: **GO on the Mac; provisional on Windows**. On the Mac, the call track and echo cancellation pass a real acoustic test
> (speech played through the laptop speakers, run again on 2026-12-20 with Anarlog's code) and a
> simulation. Real calls on headphones and on the laptop's speakers both passed on the Mac on
> 2026-12-23. Still to run: both runs on the Windows laptop. See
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
| The call's audio is captured, in step with the microphone | **Pass.** Tap self-tests and two 3.3-minute acoustic runs, the second with Anarlog's code | Builds (cross-compiled); laptop run to do |
| The other side's words appear once, on speakers | **Pass (real call):** 0.1% of their words duplicated with echo cancellation, against 96% without it. Acoustic test: 0.4% of their words duplicated with echo cancellation, against 86% without it (1.2% against 98% in the first run) | Laptop run to do |
| The other side's words appear once, on headphones | **Pass (real Teams call):** no repeated phrases in 10.5 minutes, and none under the wrong name (see Results) | Laptop run to do |
| Your own words never appear twice | Simulated pass in normal calls. Open: when your voice comes back on the call, Anarlog's filter keeps it once, but as "Other side" (see Results) | Laptop run to do |
| A real Teams call | **Pass** on headphones and on speakers | To do (steps below) |

The approach works. Two separate tracks, kept in step by the microphone's clock, give clean
"You" / "Other side" labels without diarization, and WebRTC's echo canceller (AEC3) removes the call's
echo from the microphone when it plays on speakers. Text de-duplication alone isn't enough: it left
7–16% of the other side's words duplicated. It stays as a cheap backstop.

The capture and de-duplication now reuse Anarlog's code wherever it has an equivalent (see
[Prior art](#prior-art)).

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
- **macOS: a global process tap** (`macos_tap.rs`), set up as Anarlog's capture helper does it.
  - It taps everything the Mac plays except Folio (`CATapDescription
    initMonoGlobalTapButExcludeProcesses`).
  - The tap goes in a private aggregate device that holds only the tap, with auto-start and drift
    compensation on, read by an IO proc. As in Anarlog, Sokki and OpenWhispr, there's no Swift helper:
    `objc2-core-audio`, already a Folio dependency, gives the same calls.
  - The tap is rebuilt when the default output changes, or when the tap's format changes (a Bluetooth
    headset switching to call mode keeps the output but changes its rate).
  - Anarlog's watchdog: the tap is rebuilt when it delivered before but has been quiet for 3 s while
    another process plays. After closing a tap it waits 250 ms for the device to settle, then retries
    every second until one opens.
- **Windows: endpoint loopback of the output in use** (`windows_loopback.rs`), Anarlog's code ported to
  the `windows` crate.
  - It uses the default output, unless no other process has an active session on it; then it uses the
    first output that has one.
  - It checks every 2 s, and switches only after two checks in a row name the same other output. It
    opens the new capture before closing the old one, and keeps the old one if the new one fails.
  - cpal opens a capture stream on the render endpoint with `AUDCLNT_STREAMFLAGS_LOOPBACK`; Anarlog
    does the same through the `wasapi` crate.
- **Echo cancellation** (`echo.rs`).
  - It uses sonora 0.3.0, a pure-Rust port of WebRTC AEC3 (BSD-3-Clause, no build script). AEC3 is
    also what OpenWhispr runs. Anarlog's own canceller can't be reused: its ONNX models carry no
    licence or provenance.
  - It cleans the microphone live, 10 ms at a time, with the call track as the reference, before the
    microphone is written.
  - The microphone is held back 100 ms, so the reference always leads; AEC3 can't remove an echo that
    comes before its reference. Sokki uses 150 ms. It needed the extra margin because a microphone
    restart left a gap unfilled, which the two-track clock here rules out.
  - It runs only when the output isn't headphones, judged by Anarlog's tests:
    - macOS: the helper's conservative test. Built-in output counts with the headphone jack's data
      source; Bluetooth or USB only when named like headphones and not like a speaker. Anything it
      can't place keeps echo cancellation.
    - Windows: named like headphones, or Bluetooth (from the adapter's enumerator) unless named like a
      speaker.
  - The raw microphone is kept as `.mic-raw.wav` for the spike's measurements only.
- **Text de-duplication** (`dedup.rs`), at Stop: Anarlog's bleed filter, ported unchanged apart from
  Folio's segment types.
  - A microphone word matches a call word with the same text that starts within 1 s of it.
  - The matches are chained in order. Runs of two or more, with gaps of 1 s or less, are removed from
    the microphone. A single "yes" both sides say stays.
  - The call track is never changed.
  - Anarlog's own five tests for it pass against the port. They ran from a scratch crate and aren't
    committed.
- **Labels.** The microphone is "You". The call is "Other side", or "Other side 1", "Other side 2"…
  when speakers were asked for, diarizing the call track alone. These are the transcript's speaker ids,
  so the app shows them unchanged.
- **The call is transcribed at Stop**, with the file pipeline (Parakeet in ~15 s pieces). The two
  tracks' words are interleaved by time, split where either side pauses for 0.8 s.
- **What the spike records** in `<recording>.call.json`:
  - each output used, and whether it was taken for headphones;
  - each open and rebuild, and why;
  - callbacks, and how many held only exact zeros;
  - the arrival rate against the rate the device reports. Sokki saw a tap deliver 16 kHz while it
    reported 48 kHz. This checks whether Anarlog's rebuild on a format change is enough.
- **Spike-only switches.**
  - `FOLIO_CALL_CAPTURE=0` turns call capture off.
  - `FOLIO_CALL_AEC=0` turns echo cancellation off.
  - `FOLIO_CALL_TAP_CPAL=1` reads the tap through cpal, as the first prototype did.
  - `FOLIO_CALL_TAP_SUBDEVICE=1` adds the output to the aggregate as its clock, as Sokki does.
  - Launch hooks raise the permission prompts (`FOLIO_CALL_CAPTURE_ASK`), run a silent tap self-test
    (`FOLIO_CALL_CAPTURE_SELFTEST`), and drive start and stop from a file (`FOLIO_CALL_CAPTURE_CONTROL`),
    so an unattended test needs no keystrokes and no Accessibility.

## Prior art

Read from source on GitHub, never built or run:
- Sokki `feynnon/sokki@3b700d1` (meeting code MIT; its autocorrect crates and `mobile/` are GPL-3.0
  and were not read for reuse);
- Anarlog `fastrepl/anarlog@2fab7ca` (MIT outside `enterprise/`);
- OpenWhispr `OpenWhispr/openwhispr@34ff0ff` (MIT).

**What the prototype reuses.** Anarlog's code is ported, with its MIT notice
(`Copyright (c) 2023-present Fastrepl, Inc.`) in each file that uses it:

| Folio | From Anarlog at `2fab7ca5fd75c7e0fc12b638f16df45f3a62c692` |
|---|---|
| `dedup.rs` | `crates/listener2-core/src/batch/bleed.rs`: the matching, the in-order chaining and the run rule, unchanged |
| `windows_loopback.rs` | `crates/audio-actual/src/speaker/windows.rs`: `open_render_device`, `has_foreign_active_session`, `EndpointFollower`. `crates/audio-device/src/windows.rs` and `device.rs`: `is_headphone`, the transport from the adapter's enumerator, `name_suggests_speaker` |
| `macos_tap.rs` | `tools/meeting-capture/Sources/CaptureCore/OutputRoute.swift`: `isHeadphones`, with its name patterns. `CallAudio.swift`: the aggregate device's settings |
| `mod.rs` | `CallAudio.swift`: the watchdog (3 s, a tap that delivered before, something playing), the rebuild triggers, the 250 ms settle and 1 s retry |

`tools/meeting-capture` was ported into Anarlog from Fastrepl's GPL Char, and Fastrepl relicensed it
under MIT there. Folio takes it from Anarlog only, never from Char.

Written for Folio, because none of the three has it:
- keeping the two tracks in step, by the microphone's clock (`align.rs`). Anarlog's older Rust path
  pairs chunks by count with no drift correction; its helper places them by host time;
- the hooks into the recorder;
- the labels.

Nothing is taken from Sokki's or OpenWhispr's code. Sokki's lessons are used: the hold-back before
echo cancelling, and measuring the arrival rate.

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

"Dedup" is Anarlog's bleed filter, as ported. The last column is the first prototype's own filter,
which also removed the call track's copy of your returning voice; it was replaced by Anarlog's.

| Condition | Variant | Echo words | Echo % | Own WER % | Own words on the call track | Mic words removed | First filter: echo % / own WER % |
|---|---|---|---|---|---|---|---|
| headphones | raw | 2 | 0.8 | 24.8 | 0 | | |
| headphones | AEC | 3 | 1.2 | 22.4 | 0 | | |
| headphones | AEC + dedup | 3 | 1.2 | 22.4 | 0 | 0 | 1.2 / 22.4 |
| speakers −10 dB, 40 ms | raw | 210 | 82.0 | 27.6 | 0 | | |
| speakers −10 dB, 40 ms | raw + dedup | 27 | 10.5 | 27.6 | 0 | 184 | 6.6 / 27.6 |
| speakers −10 dB, 40 ms | AEC | 2 | 0.8 | 25.6 | 0 | | |
| speakers −10 dB, 40 ms | AEC + dedup | 2 | 0.8 | 25.6 | 0 | 0 | 0.8 / 25.6 |
| speakers 0 dB, 40 ms | raw | 206 | 80.5 | 32.0 | 0 | | |
| speakers 0 dB, 40 ms | raw + dedup | 19 | 7.4 | 29.2 | 0 | 201 | 5.9 / 29.2 |
| speakers 0 dB, 40 ms | AEC | 1 | 0.4 | 27.6 | 0 | | |
| speakers 0 dB, 40 ms | AEC + dedup | 1 | 0.4 | 27.6 | 0 | 0 | |
| speakers −10 dB, 150 ms | raw | 221 | 86.3 | 33.2 | 0 | | |
| speakers −10 dB, 150 ms | raw + dedup | 28 | 10.9 | 32.4 | 0 | 196 | 7.8 / 32.4 |
| speakers −10 dB, 150 ms | AEC | 1 | 0.4 | 24.8 | 0 | | |
| speakers −10 dB, 150 ms | AEC + dedup | 1 | 0.4 | 24.8 | 0 | 0 | |
| speakers, own voice returns 0.45 s later at −12 dB | raw | 212 | 82.8 | 26.4 | 171 | | |
| speakers, own voice returns | raw + dedup | 30 | 11.7 | 93.6 | 171 | 355 | 9.8 / 27.2 (6 on the call track) |
| speakers, own voice returns | AEC | 1 | 0.4 | 25.6 | 171 | | |
| speakers, own voice returns | AEC + dedup | 0 | 0.0 | 90.0 | 171 | 164 | 0.0 / 26.4 (14 on the call track) |

- **With echo cancelling, the filter has nothing left to do.** It removed no words in any normal
  condition. On its own it leaves 7–11% of their words duplicated, a little more than the first
  filter's 6–8%.
- **Your voice coming back on the call is Anarlog's blind spot.** This happens when the other side's
  echo cancelling misses it. The filter treats the earlier copy, on your microphone, as the echo, and
  removes it: 164 of your 250 words went. Your words then appear once, but as "Other side", 0.45 s
  late, with the call's audio quality.
- Teams, Zoom and Meet all cancel echo on each participant's side, so this should be rare; none of
  the three projects reports it. The Teams test will show whether it happens. If it does, the fix is
  the first filter's second direction: drop call-track words that repeat the microphone 0.3–2 s later.
  Until then, Anarlog's rule stays as it is.

AEC3's own figures: ERLE 11.7–13.7 dB, and delay estimates of 36 ms and 148 ms for the simulated 40 ms
and 150 ms delays. With headphones (no echo), AEC did no harm: own WER 22.4% against 24.8% raw.

### Acoustic runs on the Mac: speech through the laptop speakers

The test Folio recorded through its control file. The setup:
- **Output:** MacBook Pro speakers at 50% volume; built-in microphone.
- **The call:** `far.wav`, played by a process the tap captured.
- **"You":** `near.wav`, played by a second process the tap was told to leave out
  (`FOLIO_CALL_TAP_EXCLUDE_FILE`), through the same speakers.
- **The conversation:** the same as the simulation, 3.3 minutes long.
- Every run's recordings were scored, then deleted.

**Retest, 20 December, with Anarlog's code** (IO proc, Anarlog's bleed filter and watchdog).
- The user was present and agreed.
- The microphone's input volume was raised from 33% to 75% for the run, then put back.
- A first try at 33% was too quiet to measure. The microphone heard the speakers barely above the
  room, which sat at −40 dBFS with nothing playing.

| Variant | Echo words | Echo % | Own WER % | Mic words removed |
|---|---|---|---|---|
| raw microphone | 219 | 85.5 | 62.0 | |
| raw + Anarlog's filter | 42 | 16.4 | 61.2 | 187 |
| **as recorded (AEC3 live)** | **1** | **0.4** | **45.6** | |
| as recorded + Anarlog's filter | 1 | 0.4 | 45.6 | 0 |

- **Call track.** It lined up with the call audio at correlation 0.95, and its WER was 16.0%. It
  received 200.6 s of call audio, plus 0.36 s of silence padding. There were no errors, stalls or
  rebuilds. The measured arrival rate was 47,997 Hz, against the 48,000 Hz the tap reports.
- **Level.** At the microphone, the call was 2.2 dB louder than "you". After AEC it was 2.9 dB quieter,
  and the recognizer heard one word of it.
- **AEC3.** It found a delay of 112 ms and reported 3.0 dB ERLE. It cost 10.3 ms per second of audio,
  1.0% of one core, in the test build.
- **Transcript.** "You" and "Other side" turns interleave in order.
- **Own WER is higher than in the first run on both tracks** (raw 62% against 41%). That fits a noisier
  room and a higher microphone gain. AEC still improved your words rather than harming them.

**First run, 18 December, with the first prototype** (cpal, the first filter). The echo cancelling is
unchanged since. The "first filter" rows can't be re-scored with Anarlog's, because the recordings are
gone.

| Variant | Echo words | Echo % | Own WER % | Removed (mic / call) |
|---|---|---|---|---|
| raw microphone | 250 | 97.7 | 40.8 | |
| raw + first filter | 40 | 15.6 | 40.0 | 215 / 2 |
| **as recorded (AEC3 live)** | **3** | **1.2** | **28.8** | |
| as recorded + first filter | 3 | 1.2 | 28.8 | 0 / 0 |

- **Call track:** correlation 0.97, WER 13.7%, 195.4 s received, plus 4.9 s of padding.
- **Level:** at the microphone the call was 1.8 dB louder than "you"; after AEC, 7.2 dB quieter.
- **AEC3:** delay 136 ms, ERLE 6.2 dB. Unoptimised, it cost 22% of a core.
- **The first prototype's dead-tap watch misfired.** It reopened the tap 11 times during the call's own
  silences, because a player, like a call app, can play true digital silence. It cost padding but no
  words. The prototype no longer reopens on zeros (see Risks).

### Real Teams call, on headphones (Mac, 23 December)

A 10.5-minute Teams call between two people, on Sony WH-1000XM5 headphones over Bluetooth. The user
recorded it in the test Folio. Wispr Flow's notetaker transcribed the same call, which gave a second,
independent record of who said what.

| Check | Result |
|---|---|
| Words saved | You 710, Other side 654 |
| Phrases of 3 or more words on both sides within 2 s | 0 |
| 4-word phrases on the opposite side from Wispr's transcript | 0 of 709 (You), 0 of 651 (Other side) |
| Words removed by Anarlog's filter | 0 |
| Words that differ from Wispr's, fillers left out | You 10.6%, Other side 12.9% |

- **The last row is disagreement, not an error rate.** Wispr's transcript is also a recognizer's
  output. It covers the call from where Folio started recording, a few turns in. Many of the
  differences are one product name that Folio misheard in several ways; others are spelling, such as
  "every day" and "everyday".
- **Capture:** 628.8 s received, 0.14 s of padding, nothing dropped, no errors or rebuilds. The arrival
  rate measured 47,999 Hz against the reported 48,000 Hz.
- **Headphones were recognized**, so AEC was bypassed for the whole call.
- **Digital silence is normal in Teams.** 9,222 of 58,951 callbacks were all zeros, and the longest
  silent stretch was 64 s. Reopening the tap on zeros would have misfired here too (see Risks).
- **Your microphone clipped** in 2,035 samples (0.02%).
- **Transcribing the call track at Stop took 59 s.** Meanwhile the user saw only their own words and
  thought the other person hadn't been recorded. The real build must show the other side live.

### Real call, on the laptop's speakers (Mac, 23 December)

The first 20 minutes of a recording the user made during a call, on MacBook Pro speakers with the
built-in microphone at its normal 33% input volume. The call's sound stops at about 18 minutes. The
raw microphone track shows what would have happened without echo cancellation. An echo word is one
in a run of two or more that also appears on the call track within 2 s.

| Microphone track | Words | Echo words | % of the other side's 2,263 words |
|---|--:|--:|--:|
| raw | 2,746 | 2,166 | 95.7 |
| **as saved (AEC3 live, then Anarlog's filter)** | **470** | **3** | **0.1** |

- **AEC did all the work.** Anarlog's filter removed no words. The 3 echo words are one phrase.
- **Your own words survive.** In the 4 minutes where the user spoke most, the raw track has 396 more
  words than the call track, and the saved track has 408. There is no reference transcript of this
  call, so its accuracy isn't measured.
- **Level.** While the call played, AEC took the microphone from about -21 dBFS to -54 dBFS.
- **AEC3** found a delay of 116 ms and reported 14.5 dB ERLE. It cost 10.8 ms per second of audio, 1.1%
  of one core.

**The user forgot to stop, so it ran for 272 minutes.** That tested two more things:
- **Capture held for 4.5 hours.** No errors or rebuilds; 4.7 s padded and 4.5 s dropped in 16,337 s; the
  arrival rate measured 48,000 Hz.
- **Stop took 25.6 minutes** to transcribe the call track, and the user thought Folio was stuck. The
  call track must be decoded live, and finishing needs real progress.
- **It went on recording the room for hours after the call.** The real build needs to notice that a call
  has ended (see The interface this needs). Everything after 20 minutes was deleted, audio and text.

### Transcription accuracy on the real call (Mac, 23 December)

The Teams call's two tracks, decoded by `tools/asr-bench` and scored against Wispr Flow's transcript
from where Folio started recording. **These figures are disagreement with another recognizer, not error
rates.** It is one call with two tracks, so a gap of a point or two could be chance. The call's audio,
transcripts and bench pack stay on the user's Mac and aren't in the repo.

One product name comes up 16 times in Wispr's transcript, 8 on each side. "Name" counts how often each
run wrote it correctly.

**Models**, all with the bench's default `vad:0.8/120`, greedy:

| Model | Differs % | Name (of 16) | Word timings |
|---|--:|--:|---|
| Parakeet Unified EN | 10.7 | 0 | yes |
| Qwen3-ASR 0.6B | 10.7 | 0 | none |
| Qwen3-ASR 0.6B, prompted with 5 names | 11.1 | 12 | none |
| Parakeet v2 (shipped) | 11.9 | 0 | yes |
| Parakeet Ultra | 12.0 | 0 | yes |
| Parakeet v3 | 12.2 | 0 | yes |
| Cohere Transcribe | 13.7 | 0 | none |
| Parakeet Redux | 15.3 | 0 | yes |

**Folio's own cuts**, `energy:15/5`:

| Model | Decoding | Differs % | Name (of 16) |
|---|---|--:|--:|
| Parakeet v2 (shipped) | greedy | 9.9 | 0 |
| | beam 4 | 11.1 | 0 |
| | beam 4, hotwords at 1.5 | 11.1 | 0 |
| | beam 4, hotwords at 3 | 111.4 | 6 |
| | beam 4, hotwords at 5 | 362.0 | 43 written |
| Parakeet Unified EN | greedy | 8.9 | 0 |
| | beam 4 | 8.5 | 0 |
| | beam 4, hotwords at 1.5 | 8.5 | 0 |
| | beam 4, hotwords at 3 | 8.2 | 4 |
| | beam 4, hotwords at 5 | 15.6 | 15 |

- **Folio's 15 s cuts are right for calls too.** They take v2 from 11.9% to 9.9%. `energy:30/5` scores
  the same (9.9%).
- **Names are the clearest weakness.** No model wrote the product name correctly without being told it.
- **Don't use hotwords with Parakeet.** Where they are strong enough to help, they invent names: at 3,
  v2 wrote one place name 658 times, where Wispr has it once. Unified does the same at 5. This answers
  D5 in [`voice2text-lessons-2026-11.md`](../research/voice2text-lessons-2026-11.md) for this call.
  - Parakeet's hotwords file needs names split into the model's word pieces. Whole words are skipped,
    with only a log line to say so.
- **Prompting Qwen3 works better but overuses the names.** It wrote two of them 4 times each, where
  Wispr has each once. It also has no word timings, which the editor and speaker labels need.
- **The Vocabulary page is the best tool today.** Correcting the commonest mishearings afterwards
  (calculated on the saved text, not run in the app) gives:

  | Model | Differs % | Name (of 16) |
  |---|--:|--:|
  | Parakeet v2, two corrections | 9.9 → 9.3 | 8 |
  | Parakeet Unified EN, one correction | 8.9 → 8.2 | 10 |

  The corrections came from this same call, so the next call is the fair test. Some mishearings were
  ordinary words, which can't safely be corrected.
- **Unified EN is worth another look, but not a switch yet.** It was 1 point closer here and misheard
  the name more consistently. It did worse than v2 on the long room meetings in the earlier bench, and
  its licence hasn't been reviewed.

**Next:** correct 2–3 minutes of a call by hand as a true reference, then compare v2 and
Unified EN on it and on the Windows laptop. None of this blocks call capture.

### Tap self-test (silent)

Folio played a 17.4 s speech clip into a tap of itself that kept the sound off the speakers.

| | First prototype (cpal) | Now (IO proc) |
|---|---|---|
| Correlation with what was played | 0.986 | 0.965 |
| Level ratio | 0.985 | 0.985 |
| Lag | 0.1 ms | 0.1 ms |
| Callback interval p50 / p99 | 10.67 / 10.8 ms | 10.67 / 10.72 ms |

At the start, the capture began slightly ahead of the test's 10 ms clock. The drift control trimmed
the 0.27 s excess, as designed.

**Permission.** macOS asked again for System Audio Recording for the rebuilt test app, but not for the
microphone: it still held that grant for the app's bundle id.

### CPU

| Work | Mac (M5 Pro) | Modest Windows laptop |
|---|---|---|
| AEC3, 16 kHz mono, optimised | 0.3–0.7% of one core (bench, two runs); 1.0% in the test app | To do: the laptop's `.call.json` gives it (`aec.cpu_ms_per_audio_s` ÷ 10 = % of one core) |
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
2. **macOS, Bluetooth in call mode.** Sokki saw a tap deliver 16 kHz while it reported 48 kHz. Anarlog
   rebuilds the tap when its format changes, and so does the prototype. The arrival rate is measured
   and logged. In the Teams call on Bluetooth headphones the reported rate was right, but the report
   doesn't say which microphone was in use, so a headset in call mode is still untested.
3. **A tap that delivers only zeros.** Anarlog's watchdog catches a tap that stops delivering. It
   doesn't catch Sokki's failure: exact zeros for the rest of a call, during Bluetooth decoding
   errors. The prototype's first version reopened the tap on exact zeros, but that also fired 11 times
   in 3 minutes during a call app's own digital silence. Following Anarlog, the prototype now only
   counts zero callbacks. The real build should warn "Folio can't hear the call" rather than rebuild
   silently. A real Teams call had 64 s of exact zeros, so the warning can't rely on a short silence.
4. **Wrongly judging the output.**
   - Speakers taken for headphones: no AEC, and de-duplication alone left 7–16% duplicated. Anarlog's
     Mac test is conservative to avoid exactly this; its Windows test counts any Bluetooth output that
     isn't named like a speaker.
   - Headphones taken for speakers: AEC runs with no echo to remove, and did no harm in the simulation.
   - Realtek drivers that expose one "Speakers/Headphones" endpoint may report speakers with headphones
     plugged in. That costs CPU, not words.
5. **Permission.** macOS gives no public way to ask about the system-audio permission. The first
   prototype asked TCC's private preflight, which read "not decided" until Folio was relaunched. It is
   gone: none of the three projects uses it. A tap that won't open is reported with its OSStatus, as
   Anarlog does, and a refused one gives a silent call track. So the UI must explain the permission and
   watch for silence.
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
     use, re-checked every 2 s. Which output, when to switch or rebuild, and the watchdog follow
     Anarlog's code (MIT), ported with its notice.
   - Live WebRTC AEC3 (sonora, BSD-3) on the microphone when the output isn't headphones, with the
     microphone held back 100 ms; headphones judged by Anarlog's conservative test. Anarlog's
     word-level bleed filter as a backstop.
   - The call track is decoded live through the same decode queue as the microphone's record. Call audio
     is clean, so VAD-gating its pieces is safe and saves decode time.
   - Labels "You" and "Other side"; diarize only the call track, when there's more than one remote voice.
   - Health: Anarlog's stall watchdog and rebuild triggers, plus a "Folio can't hear the call"
     warning for a call track of zeros.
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
- **A sign that the call is being recorded**, from the start. In the real call, seeing only their own
  words made the user think the other person was missing.
- **A question when a call starts, and a stop when it ends.** All three projects detect a call by an app
  taking the microphone.
  - *Start:* ask at the edge of the screen; never start alone (Sokki, Anarlog, OpenWhispr).
  - *End:* the app has let go of the microphone and the call's sound has also been quiet for 5 s, because
    some apps release the microphone on mute (`OpenWhispr/openwhispr@34ff0ff:src/helpers/meetingAutoEndController.js`).
  - Then count down 30 s before stopping (`fastrepl/anarlog@2fab7ca:apps/desktop-gpui/src/meeting/schedule/auto_stop.rs`),
    and carry on if the call comes back (`feynnon/sokki@3b700d1:MEETINGS.md`).
  - Nothing said after the call ended is kept, unless the user chooses to keep recording.
- **A warning when the call goes silent** for a long time while a call app plays: "Folio can't hear the
  call".

## Tests to write if this code is kept (to agree first)

All through public interfaces:
- **Aligner:** the call track stays the same length as the microphone through underruns, pauses and
  gaps; it trims a lag that stays above 40 ms; it loses nothing when the recorder stalls and catches up.
- **De-duplication:** Anarlog's own five bleed tests, ported to Folio's types. They already pass
  against the port in a scratch run.
- **Recorder:** after pause, resume and a device reopen, `<rec>.wav` and `<rec>.call.wav` have equal
  lengths.

## The call test (needs a person and a real Teams call)

The pass test is a Teams call on laptop speakers, then again on headphones. Each time, the other
party's words must appear once, and your own words must never appear twice.

Before each call, ask the other person whether it's all right to record it. Each run takes about 3
minutes.

### On the Mac

Both runs are done (23 December). The steps stay here for a repeat.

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

1. Install `Folio-test-s8-cb57e41_x64-setup.exe` over the current Folio.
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

- Apple M5 Pro (18 cores), 48 GB, macOS 27.2 (26B123); 27.3 (26C62) for the Teams call. Rust 1.99.1.
- cpal 0.18.2, objc2-core-audio 0.3.2, sonora 0.3.0, sherpa-onnx 2.0.4 (the engine).
- Parakeet TDT 0.6B v2 int8 from `~/folio-bench-models`.
- Bench clips from `~/folio-bench-pack`: AMI SDM and Earnings-22.
- Windows build: cross-compiled on the Mac with cargo-xwin, `--features hardened,call-capture-spike`,
  with the release model-pack key.
- The spike's Mac app was a debug bundle with its own bundle id, `uk.kindtech.folio.s8spike`, so its
  permissions and data stay apart from the user's Folio. It used a scratch library.

## Commands

```sh
# Accuracy on a real call: a private pack with one clip per track (kept out of the repo)
FOLIO_MODELS_DIR=~/folio-bench-models asr-bench run --pack <pack> --set call --segmenter energy:15/5 \
  --model parakeet-unified-en-0.6b [--decoding beam:4 --hotwords <pieces.txt> --hotwords-score 3]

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

