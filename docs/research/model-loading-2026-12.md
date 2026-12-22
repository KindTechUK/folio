# When transcription apps load the speech model (Dec 2026)

> Recorded 2026-12-18. Read from each project's source and issue tracker on GitHub.
> Purpose: before Folio gets the speech model ready ahead of a recording, check how comparable apps
> decide when to load it, how long they keep it, whether people can change that, and what they show
> meanwhile. Claims cite the project's own files, issues or PRs; "not found" means we looked and didn't
> find it.

Projects: Meetily (`Zackriya-Solutions/meetily` @ 82e72c2), Anarlog, formerly Hyprnote
(`fastrepl/anarlog` @ 2fab7ca; issues disabled, so evidence is from PRs), OpenWhispr
(`OpenWhispr/openwhispr` @ 34ff0ff), Handy (`cjpais/Handy` @ da0efb5), Vibe (`thewh1teagle/vibe` @ 0a957b0),
Buzz (`chidiwilliams/buzz` @ c4d3277), and sherpa-onnx's own examples (`k2-fsa/sherpa-onnx` @ 279a17d, and
the `sherpa-onnx` 2.0.4 crate Folio builds with).

## Summary

Folio today loads the model when a recording starts and drops it at Stop. It records while the model
loads, and says "Live text starts in a moment, once the speech model has loaded."

The apps share three habits:

1. **Load at first use, not at launch.** Most load when recording or a job starts. Only OpenWhispr
   pre-warms at launch, and a user whose copy starts hidden at login reported that this kept their GPU
   awake all day (#3184).
2. **Record while the model loads.** Handy, OpenWhispr and Anarlog do; Meetily and Buzz make the
   microphone wait. A start that arrives mid-load joins the load instead of starting a second one.
3. **Keep it for a short idle window, then release it.** Five minutes is the most common default (Handy,
   Vibe). During 2026 the apps moved toward this from both ends: Handy and OpenWhispr away from never
   unloading, and Meetily has a request to stop unloading after every job.

Three apps have a setting for the idle window: Handy, Vibe and OpenWhispr, all dictation-first, and mostly
added to free GPU memory. The two meeting recorders, Meetily and Anarlog, have none. No app loads when a
page opens, and none announces that the model is ready.

## Comparison

| | Loads the model | Recording while it loads | After use | Setting | While loading, shows |
|---|---|---|---|---|---|
| **Folio** | at Start, after the mic opens | records; text catches up | dropped at Stop | none | "Live text starts in a moment…" |
| **Meetily** | Record press | mic waits (120 s timeout) | unloaded at Stop and after each job | none; #929 asks for one | spinner on the record button |
| **Anarlog** | recording start | records, ~18 s queued | released after 60 s idle | none | "Preparing recording…", "Connecting" |
| **OpenWhispr** | app launch; again at dictation start if cold | records | kept until quit; opt-in 15 min unload | "Unload model when idle" (off) | nothing for speech |
| **Handy** | hotkey press; choosing a model | records | released after 5 min idle | "Unload Model" (Never … 1 h; default 5 min) | "Loading model..." after 2 s |
| **Vibe** | start of each job; after dictation ends | n/a (loads after recording) | released after 5 min idle | "Unload model after inactivity" (minutes; 0 = never) | "Transcribing…" / "Loading..." |
| **Buzz** | Record press | mic waits | freed at Stop | none | record button disabled |
| **sherpa-onnx Tauri example** | app launch | Start refused until ready | kept until quit | none | "Loading models..." |

## Per project

**Meetily.** Nothing loads at launch: the engines start empty (`frontend/src-tauri/src/lib.rs:663-678`).
- **Start:** `start_recording_with_meeting_name` validates, which loads, the model
  (`frontend/src-tauri/src/audio/recording_commands.rs:459-461`) before it opens the microphone (`:545-546`).
  The page shows "Initializing recording..." (`frontend/src/hooks/useRecordingStart.ts:156`) and gives up
  after 120 s (`frontend/src/services/recordingService.ts:30-39`).
- **Stop:** the model is unloaded once the queued audio is transcribed
  (`recording_commands.rs:1014-1019`), and again after every import or re-transcription
  (`frontend/src-tauri/src/audio/common.rs:17-26`, PR #378).
- **Setting:** none found. Open issue #929 (2026-11-16) asks for an opt-in "Keep model in memory after
  transcription": "every job reloads the model from disk". It proposes immediately (default), 5 min, 15 min
  or 1 hour.
- **Memory:** `detect_memory_gb` reads an environment variable and otherwise assumes 8
  (`frontend/src-tauri/src/audio/hardware_detector.rs:109-118`). No RAM check for speech models.

**Anarlog.** Version 2 is a native GPUI app, no longer Tauri (`README.md:114`). Nothing loads at launch
(`apps/desktop-gpui/src/application_services.rs:267-289`).
- **Start:** the on-device Parakeet model (Soniqo, Apple Silicon) loads when the live listener connects,
  after capture has started. Audio meanwhile is queued as "listener_unavailable_buffering"
  (`crates/listener-core/src/actors/source/pipeline.rs:165-169`), up to 150 chunks of 120 ms (`:24`).
- **After use:** the model is evicted after 60 s idle (`crates/transcribe-soniqo/swift-lib/src/lib.swift:508`,
  added in PR #6485), and the Whisper model likewise (`crates/model-manager/src/builder.rs:8-9`). PR #6869
  holds the lock across a load "so duplicate loads cannot happen".
- **Setting:** none found.
- **Failure:** "Live transcript paused because the local transcription model stopped responding. Your audio
  is still being saved, and the missing part will be filled in from the recording."
  (`apps/desktop-gpui/src/meeting/live.rs:472-479`).

**OpenWhispr.** The only app here that pre-warms at launch.
- **Launch:** starts the chosen local server after the windows appear (`main.js:2028-2044`), "eliminates
  2-5s cold-start delay" (`src/helpers/whisper.js:359`).
- **Dictation:** since PR #3704 (2026-12-08), a cold server is started when dictation recording begins, "so
  model loading overlaps with speech capture" (`src/helpers/localSpeechPrewarm.js:4-6`). A request during a
  load shares it (`src/helpers/whisperServer.js:619-624`).
- **Meetings:** no warm-up; the first chunk starts the server.
- **After use:** Whisper stays resident: "Off by default: the model stays resident between dictations
  (#766)" (`whisperServer.js:402-403`). Issue #3184 (closed 2026-12-17) reported that a copy started hidden
  at login held the GPU all day "only so that a dictation that may never come starts a few seconds faster".
- **Setting:** PR #3185 added "Unload model when idle", off by default: "Frees RAM and GPU memory after 15
  idle minutes… The first transcription after launch or an idle pause will be slower while the model
  reloads." (`src/locales/en/translation.json:1046-1048`; `whisperServer.js:53-55`). It also skips the
  launch pre-warm. The Cohere worker unloads after 15 idle minutes regardless (`src/helpers/cohereOnnxServer.js:11`).
- **Memory:** RAM checks exist for language models only.

**Handy.** Push-to-talk dictation.
- **Hotkey:** pressing it starts loading the model on a background thread while recording runs
  (`src-tauri/src/actions.rs:529`; PR #181, "Load model in parallel to recording"). Transcription waits for
  a load in progress (`src-tauri/src/managers/transcription.rs:1077-1082`). Choosing a model also loads it.
  Nothing loads at launch.
- **While loading:** the overlay says "Loading model..." (`src/overlay/RecordingOverlay.tsx:278-280`), in live
  mode only once a load has taken 2 s (`SLOW_MODEL_LOAD_MS = 2000`, `:38`).
- **After use:** an idle watcher unloads after the "Unload Model" setting's time
  (`src/i18n/locales/en/translation.json:573-584`). Options: Never, Immediately, 2, 5, 10 or 15 minutes, or
  1 hour. The default became 5 minutes in PR #1051 (2026-03-17; `src-tauri/src/settings.rs:150-156`): "on a
  16 GB machine, a parakeet model uses ~1 GB, even when the user hasn't transcribed in hours". It measured
  ~1.1 GB loaded against ~80 MB after unloading.
- **Memory:** the model runs in a child process so that unloading returns its memory to the OS
  (`src-tauri/src/engine_supervisor/mod.rs:1-15`). No RAM check found.

**Vibe.** Mainly file transcription.
- **Load:** the model loads in a `vibe-server` sidecar at the start of each job, or after a dictation ends.
  Nothing loads at launch or on choosing a model.
- **After use:** released 5 minutes after the last request
  (`server/crates/vibe-server/src/server/unload_timeout.rs:141-155`; default in
  `desktop/src/providers/preference.tsx:273`).
- **Setting:** "Unload model after inactivity" in minutes, 0 = never (`i18n/desktop/en-US.json:35-37`;
  PR #1259, 2026-07-15, which cites VRAM held after closing).
- **History:** in 2024 the maintainer called keeping the model "a feature… for low end computers since it's
  heavy for them to load the model" (#248).
- **Memory:** a RAM pre-check now only warns, because refusing "turned away machines that load the model
  fine, #1568" (`server/crates/whisper-rs/src/model_file.rs:144-149`).

**Buzz.**
- **Start:** live recording loads the model, or starts a whisper.cpp server and waits up to 10 s for it,
  before it opens the input stream (`buzz/transcriber/recording_transcriber.py:86, 103, 608`). The record
  button is disabled meanwhile (`buzz/widgets/recording_transcriber_widget.py:643-644`).
- **Stop:** the model is freed (`recording_transcriber.py:436-445`) or the server terminated (`:515-522`).
- **Files:** each runs in its own process (`buzz/transcriber/whisper_file_transcriber.py:135-138`).
- No setting found.

**sherpa-onnx.**
- **Command-line examples:** they create the recognizer before opening the microphone
  (`rust-api-examples/examples/parakeet_tdt_simulate_streaming_microphone.rs:180-182, 215-216`;
  `python-api-examples/vad-with-non-streaming-asr.py:457-473`).
- **Tauri microphone example:** it loads at launch on a background thread and shows "Loading models..."
  (`tauri-examples/non-streaming-speech-recognition-from-microphone/src/main.js:43`). Start is refused
  with "Models not ready" until then (`src-tauri/src/lib.rs:291-294`). It keeps the recognizer in
  `Arc<Mutex<Option<OfflineRecognizer>>>`, takes it out for the recording thread, and puts it back when
  recording ends (`lib.rs:297-305, 338-352`).
- **Threading:** the crate marks `OfflineRecognizer` `Send` and `Sync` (`sherpa-onnx` 2.0.4,
  `src/offline_asr.rs:750-751`). Searching the issues for thread safety found nothing against moving it
  between threads.

## What this means for Folio

The proposal: start loading the chosen model when the Record page opens; hand it to the next recording;
keep it a few minutes after a recording; never load at launch or keep it all the time; no new UI.

1. **Hand-over works.** sherpa-onnx's own Tauri example moves a loaded recognizer to the recording thread
   and back. No long-lived decode worker is needed.
2. **Loading when the Record page opens is new for this set, but invisible.** The others load at the first
   press, because a hotkey or a job is their first sign of intent. Folio's Start sits on a page people open
   first, so opening the page is the earlier sign. If nobody records, it costs one load and a few minutes of
   memory. It is not a UI pattern, so nothing here argues against it.
3. **Never at launch is right.** OpenWhispr #3184 is the cost of pre-warming in a tray app started at login,
   and since #57 Folio is one.
4. **A start during a load must join it.** Starts from the tray, the shortcut or the edge tab mount the Record
   page just before Start (`app/src/App.tsx:450-458`), so they land mid-load. Handy, OpenWhispr and Anarlog
   all wait for the load in progress rather than start a second one; Folio must too.
5. **Five minutes idle, then release.** That is the most common default (Handy, Vibe), between Anarlog's
   60 s and OpenWhispr's 15 min. Count it from the last use: the page opening or a recording ending.
6. **No setting.** The settings in Handy, Vibe and OpenWhispr come from dictation (used many times an hour)
   and from GPU memory and power (Handy's PR #101 "VRAM Inactivity Timer", OpenWhispr #3184, Vibe #1259).
   Folio is CPU-only and records meetings, like Meetily and Anarlog, which have no setting. If one is wanted
   later, Handy's list is the precedent.
7. **No new status.** No app announces "ready". Handy shows its loading text only after 2 s. With a warm
   model Folio's note should not appear at all, rather than flash.
8. **Check that release frees memory.** Handy, Vibe and OpenWhispr keep models in separate processes, where
   unloading returns everything to the OS. Folio links sherpa-onnx into the app, so whether dropping a
   recognizer gives the memory back has to be measured. Vibe's maintainer suspects its own in-process loads
   don't free memory between runs: "the first transcription worked and every later one failed… so memory may
   not be released between runs" (#1568, citing #1755).
   Folio already drops the model at Stop, so this is not new, but warming adds load/release cycles.
9. **Speaker labelling at Stop.** Today the recognizer is gone before speakers are labelled. Keeping it for
   the next recording adds its size to Stop's peak memory, which matters on 8 GB laptops
   (`docs/research/windows-device-tiers-2026-11.md`). Measured on the Mac, labelling an hour-long recording
   peaked at 1.66 GB with the model dropped and 2.37 GB with it kept, so Folio releases it before labelling.

## Still to check

- **On the Mac:** time from Start to live text, cold and warm; the app's memory while warm and after release;
  peak memory at Stop with speaker labelling.
- **On Windows hardware:**
  - load time on the floor laptop;
  - whether memory returns to the OS after release (a different allocator);
  - the 8 GB memory budget with a warm model and Teams open.
