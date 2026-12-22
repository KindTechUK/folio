# Data at rest

> Part of the assurance pack. Covers how stored data is protected, temp-file
> hygiene, and disposal (including one-click "Delete transcript and audio" and the BitLocker warning).

## Encryption model: rely on the firm's BitLocker (documented dependency)

The product **does not implement application-level encryption** of stored
files. This is a deliberate design decision: the app relies on the firm's
**BitLocker full-disk encryption** on the managed Windows laptop, avoiding the
key-management liability and recovery-burden of a bespoke crypto layer. All
data the app touches — input audio (read in place), in-memory working data, and
any exports the user saves — therefore sits on the **BitLocker-encrypted
volume** the firm already operates and controls.

**This is a dependency, not a feature the vendor provides.** For the data-at-rest
protection to hold, the firm must ensure BitLocker is enabled on the laptops
the app runs on. The non-processor / on-device posture (see
`non-processor-statement.md`) is independent of BitLocker; BitLocker is what
protects the locally-stored data from device theft/loss.

### Launch-time BitLocker-status check — ✅ implemented (advisory)

The app checks BitLocker status on launch and **warns the fee-earner if
encryption is not confirmed**, so privileged data is not stored unprotected.
**Implemented:** on launch the app calls the `volume_encryption_status` command.
On Windows it checks the drive holding Folio's data folder (recordings,
transcripts and model packs; see below), reading the Windows shell property
`System.Volume.BitLockerProtection`, the value File Explorer uses for its drive
icons. That works without administrator rights and in any display language.
Only *on* counts as encrypted. *Off*, *encrypting*, *decrypting*, *suspended*,
*not encryptable* and *waiting for activation* all show a dismissible amber
banner advising that recordings and transcripts be stored on an encrypted volume
(`app/src-tauri/src/system.rs`, `app/src/App.tsx`). The check **fails soft**: if
Windows reports no state, or the data folder is on a network path, it reports
`unknown` (and still warns), never erroring the app. On macOS/Linux, where
BitLocker doesn't exist, it reports `unsupported` and the app shows no banner;
rely on FileVault or LUKS through device management there.

**Known limitations:** the check covers the drive holding Folio's data folder
only. Audio imported from elsewhere (a USB stick, a network share) and exports
are wherever the user put them. Treat the banner as a reminder, not as evidence
of the firm's encryption policy.

This is an **advisory** prompt, not an enforcement gate — the firm should still
enforce BitLocker through its device-management policy (Intune/SCCM) as the
primary control; the in-app banner is a backstop, not a substitute.

## Where data is stored

`app_data` below is Folio's per-user data folder:

- **Windows:** `%LOCALAPPDATA%\uk.kindtech.folio` (`AppData\Local`), which roaming
  profiles and folder redirection don't copy to a server. Earlier versions used
  `%APPDATA%\uk.kindtech.folio` (`AppData\Roaming`). The first launch of a
  version with this change moves everything from there into `AppData\Local`
  and updates the saved paths of recordings made in Folio
  (`app/src-tauri/src/library.rs`). If a roaming profile was in use, copies
  already taken to the profile server are not removed by this.
- **macOS:** `~/Library/Application Support/uk.kindtech.folio`.
- **Linux:** `~/.local/share/uk.kindtech.folio`.

| Data | Location | Notes |
| --- | --- | --- |
| Input audio | Wherever the user keeps it | Read in place; not copied to a vendor-controlled location. |
| **Recordings made in Folio** | Per-user app-data dir, on the BitLocker volume (`app_data/library/recordings/`) | ✅ The Record page writes one 16 kHz mono WAV per recording (`app/src-tauri/src/recorder.rs`). It is written as the conversation happens, and its header is rewritten and forced to disk every 5 seconds, so a crash or power loss leaves a playable file; after recovery at most a fraction of a second is missing (spike S6). Folio records from the microphone chosen on the Record page, or the system default. If it disconnects, Folio carries on with the system default and records silence for the gap, so the recording stays aligned with the clock. Purged by "Delete transcript and audio" like an imported file, and can be deleted automatically once it is older than a chosen limit (see "Deleting old recordings automatically" below). Never leaves the device. |
| **While a recording has no saved transcript yet** | Next to the WAV, in the same folder | ✅ Two files hold text until the transcript is saved. `<recording>.record.jsonl`, the **record log**, is the transcript itself, in plain text with word times: each piece is added as it is transcribed, and forced to disk at least every 5 seconds of audio (`app/src-tauri/src/record_log.rs`). `<recording>.notes.txt` holds the private notes typed during the recording (replaced atomically about a second after each edit). They are there so that closing Folio or a crash loses nothing but the last few seconds of text, and those are transcribed from the WAV later. Both are deleted once Stop has saved the transcript holding them, and with the recording whenever it is deleted: by Discard, by **Delete** in the notice below, and by "Delete transcript and audio" if a crash left them behind. |
| **Recordings Folio closed during** | The same folder | ✅ Quitting while Folio records asks first. **Stop, save and quit** saves the transcript as usual; **Quit now, finish next time** finishes the WAV and keeps it with the two files above, as a crash does. At the next launch, every recording in that folder that no saved transcript uses (including one whose transcript alone was removed) is listed in a notice. With a record log, it offers **Open transcript**, which transcribes only the audio after the log, **Continue recording**, which adds to the same WAV and log, or **Delete**. Without one (a recording from an older version, or the speech model didn't load), it offers **Recover transcript**, which transcribes the whole WAV, or **Delete**. Each first makes the WAV's header cover all the audio that reached the disk. Delete (after a confirmation) removes the WAV, the files beside it and its deletion approval. Until the user chooses, the recording and its text stay in the folder. |
| **Recording more into a saved transcript** | The same folder | ✅ **Record more** adds to the end of the transcript's own WAV (only for a recording Folio made). The added part has its own record log and notes file until it is saved in the transcript. Discarding it cuts the WAV back to where it was and deletes both. If Folio closes meanwhile, the next launch offers **Open transcript**, which puts the added part on its end. |
| Working/decoded audio | **In memory** during a run | Current engine decodes to in-memory `f32` samples (`engine/src/decode.rs`); see temp-file note below. |
| **Saved transcripts (library)** | Per-user app-data dir, on the BitLocker volume | ✅ Each transcript is **auto-saved** as a local JSON file (`app_data/library/<id>.json`, `app/src-tauri/src/library.rs`) so past transcripts reappear on reopen. It stores the transcript text/edits, the user's private notes ("Your notes"), metadata and a **reference (path) to the source audio** — the audio itself is NOT copied into the library (one copy on disk). Purged by one-click "Delete transcript and audio". Never leaves the device. |
| Models / model packs | Verified, signed packs only | ✅ Imported packs live in `app_data/packs/`. The transcribe path loads weights ONLY from a cryptographically verified signed pack, extracted into a per-user content-addressed cache (`app_data/verified-models/`). Release builds always enforce this; a debug-only `KINDTECH_MODELS_DIR` override exists for the dev/demo. See `non-processor-statement.md` / `third-party-components.md`. |
| Settings | `app_data/settings.json` (`app/src-tauri/src/settings.rs`) | ✅ The choices under "Recording from anywhere" in Models & settings: whether Folio stays in the tray or shows in the menu bar, whether it opens at sign-in, and the recording shortcut. Nothing about any recording, transcript or person. Written when a choice is changed. Choosing to open at sign-in also adds an entry named Folio to the user's own start-up list: the registry's `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` on Windows, `~/Library/LaunchAgents/Folio.plist` on macOS. Turning it off removes the entry. Not used on Linux. |
| Preferences | `app_data/preferences.json` (`app/src-tauri/src/preferences.rs`) | ✅ The microphone chosen on the Record page (the system's id for the device and its name), and how old recordings may get before Folio deletes them. Nothing about any recording, transcript or person. Written when a choice is changed. Used on every system. |
| **Deleted recordings list** | `app_data/library/recordings/.deleted.json` (`app/src-tauri/src/cleanup.rs`) | ✅ The file name of each recording Folio deleted automatically, with when. Folio names its recordings by date and time, so the list holds no transcript text or names of people. It lets Transcripts show **Deleted**, and the editor say when, rather than "Missing". |
| Vocabulary | `app_data/my-vocabulary.json` and `app_data/vocabulary.txt` (`app/src-tauri/src/vocab.rs`) | ✅ The words Folio fixes in every new transcript after it transcribes. `my-vocabulary.json` holds the user's own fixes: each says how Folio hears a word, how to write it, where it was added (the Vocabulary page, or Find & replace in a named transcript) and when. It's written when the user adds or removes one (atomically). `vocabulary.txt` is the organisation's, installed by IT; Folio only reads it. A fix may be a client's name, and the transcript name kept with it may say who it's about. Export writes the user's fixes to a `.txt` file at the path chosen in a native save dialog. Never leaves the device. |
| Exports (DOCX/JSON/text) | DOCX: the path chosen in a native save dialog. JSON/text: the webview's download location (typically the user's Downloads folder; behaviour depends on the OS webview) | Expected to be on the BitLocker volume; carries the draft disclaimer. |

The webview's file access is **narrow** (`app/src-tauri/capabilities/default.json`):
`core:default`, the native open/save dialogs (`dialog:allow-open`,
`dialog:allow-save`), `fs:allow-write-file` (used to write the DOCX to the
path the user picked), and `core:webview:allow-set-webview-zoom` (lets
Cmd/Ctrl + and − zoom the window on macOS and Linux; it touches no files). The webview has no fs read permission; audio playback
uses the asset protocol scoped to `$AUDIO/*` and `$DOCUMENT/*`
(`tauri.conf.json`), plus the recordings folder above, which the backend adds
at startup for playback of Folio's own recordings. Library, pack, and
model-cache files are read and written by the Rust backend only.

The tab shown on the edge of the screen while recording is a second, separate window. Its own
capability (`app/src-tauri/capabilities/indicator.json`) lets it listen for and send events: no
dialogs, files or window controls. Folio's own commands, such as reading or deleting a transcript,
are refused to it (`main_window_only` in `app/src-tauri/src/anywhere/mod.rs`).

Notifications say that recording has started, that Folio is still recording, or that a transcript
was saved, with the recording's date, time and length. They never hold any of the transcript. The
operating system shows them, and may keep them in its own notification list until they're cleared.

The quick actions on right-clicking Folio's taskbar button are its Jump List, which Windows keeps
on disk so it can show them while Folio isn't running: a file in
`%APPDATA%\Microsoft\Windows\Recent\CustomDestinations` (`AppData\Roaming`, so a roaming
profile copies it). It holds each action's name ("Start recording", "Import recordings…" and so
on), the path to Folio's program and the argument it starts Folio with
(`app/src-tauri/src/anywhere/desktop/quick_actions.rs`): nothing about any recording, transcript
or person. Folio rewrites it when what it offers changes, and uninstalling Folio deletes it. The
Dock menu on a Mac is made each time it opens and isn't stored.

## Temp-file hygiene

**Intent:** working/temp files (audio decode scratch, model scratch) must
live on the encrypted volume in the app's **own** directory — never an arbitrary
system temp location — and be **wiped on completion**.

**Honest current state:** the implemented engine **decodes audio in memory**
(Symphonia → Rubato → `f32` samples) and does **not** write a separate decode
scratch file to disk (no `tempfile`/`temp_dir`/scratch writes appear in
`engine/src/`). So today there is **no decode temp file to leak**, which is a
stronger position than a wipe-on-completion routine. The recorder writes the
recording itself, which is the user's record of the conversation, and the record
log and notes beside it (above), which are deleted once the transcript is saved.
None of them is a scratch file. However:

- A formal, app-owned scratch directory with a guaranteed wipe-on-completion
  routine is **🚧 roadmap**, for any future code path that does spill to disk (e.g. very
  long inputs, or if a future engine path requires on-disk intermediates).
- Reviewers should treat "no temp files written today" as the verifiable fact,
  and "explicit app-owned scratch + wipe" as committed direction — not claim the
  wipe routine exists.

## Disposal: one-click "Delete transcript and audio" — ✅ implemented

A one-click action removes a transcript and its audio when the
fee-earner is done. **Implemented:** a "Delete transcript and audio" button (in the header of an open transcript) calls the backend, which
resolves the saved source path, requires it to be exactly a file the user
picked in the native file dialog or a recording Folio made, rejects symlinks,
and displays the path in a native confirmation dialog before deletion. It then **purges the saved library entry**
for that transcript (`delete_session`) and clears the in-memory transcript
(`app/src-tauri/src/system.rs`, `library.rs`, `app/src/App.tsx`). The deletion
helper is idempotent (an already-gone file counts as deleted) and reports any
genuine failure rather than crashing.

**Honest scope:** the on-disk footprint of a transcript is the **source audio** (the
user's own file, referenced not copied, or the recording Folio made) plus the
**saved transcript JSON** in the library — "Delete transcript and audio" removes both. The engine writes no temp/scratch file
(in-memory decode, above) and there is no vendor-side copy. Exports the user
separately saved elsewhere are deleted by the user through the OS. A saved
transcript can also be removed from the Transcripts view (this leaves the source
audio in place). Because the vendor never receives the data, there is no vendor-side deletion to request or verify.

### Deleting old recordings automatically — ✅ implemented

Under **Deleting recordings** in Models & settings, the user can have Folio delete the audio of its
own recordings once they are older than 7, 30 or 90 days, or a year. It is off until chosen. Only
WAVs in `app_data/library/recordings/` that a saved transcript holds all of are deleted, with the
files kept beside them and their approval (`app/src-tauri/src/cleanup.rs`); transcripts and notes
stay. Age is the time since the file was last written. Folio never deletes the recording in
progress, one another running Folio is using, one whose added part isn't in its transcript yet,
one with no transcript (those are offered for recovery), or the recording of the transcript open
in the editor. Imported files are never touched: they aren't in that folder. When the chosen limit
already covers some recordings, Folio says how many and asks before deleting them. After that it
deletes old recordings when it starts and once a day while it runs.

## Summary for the reviewer

- ✅ No app-level crypto by design; relies on firm BitLocker (documented
  dependency).
- ✅ Webview file access is limited to the open/save dialogs and writing the
  user-chosen DOCX path; no fs read permission.
- ✅ No decode temp/scratch file is written today (in-memory decode). The
  recorder writes the recording WAV and, until its transcript is saved, the
  transcript so far and a notes file next to it, all crash-safe, in app data.
- ✅ Exports carry the machine-draft disclaimer.
- ✅ Transcripts are auto-saved to a local on-device library (app-data dir, on
  the BitLocker volume); the source audio is referenced by path, not copied.
- ✅ Launch-time BitLocker-status banner (advisory) and one-click "Delete transcript and audio"
  (removes the source audio + purges the saved library entry + clears the
  transcript) are implemented.
- ✅ Optional automatic deletion of Folio's own recordings past a chosen age; transcripts and notes
  stay, imported files are never touched.
- ✅ Models load ONLY from cryptographically verified signed packs at
  transcription time (enforced in release builds).
- 🚧 An explicit app-owned scratch dir with wipe-on-completion remains roadmap
  for any future code path that spills intermediates to disk (none does today).
