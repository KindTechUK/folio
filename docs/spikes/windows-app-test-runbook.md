# Runbook: testing the Folio app on a Windows laptop

> Purpose: check the things CI can't see. The `windows` CI job already builds and runs the engine and
> app tests on `windows-latest` on every push, so this runbook doesn't repeat them. It covers the
> installer and its warnings, a first-time person following [`get-started.md`](../get-started.md), real
> microphones, BitLocker, normal (non-admin) accounts, and speed and memory on an ordinary CPU.
> Model accuracy and speed across models have their own runbook:
> [`windows-bench-runbook.md`](windows-bench-runbook.md).

## 1. Getting the builds to the tester

The tester downloads everything from GitHub. Test builds go on a **public pre-release** whose tag
doesn't start with `v`: a `v…` tag starts `release.yml`, which builds and publishes a real
release. A pre-release is never marked "Latest", so `get-started.md`'s download link is unaffected.

What the tester downloads:

| File | From |
|---|---|
| The test installer(s), ending `x64-setup.exe` | The test pre-release. Its notes say which commit each was built from. |
| `windows-diagnose.ps1` and the test audio | The test pre-release. |
| `asr-parakeet-tdt-0.6b-v2.zip`, `diarization-pyannote-campplus.zip` | The latest release with packs ([v0.2.1](https://github.com/KindTechUK/folio/releases/tag/v0.2.1)). Keep them zipped: unzipping is part of the test. |

**Making a test pre-release** on a Mac:

```sh
scripts/build-windows-on-mac.sh /path/to/vendor-public.spki.pem
cp app/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/Folio_*_x64-setup.exe \
  "Folio-$(git rev-parse --short HEAD)_x64-setup.exe"
gh release create windows-test-YYYY-MM-DD --prerelease --latest=false --target "$(git rev-parse HEAD)" \
  --title "Windows test build (YYYY-MM-DD)" --notes-file notes.md \
  Folio-*_x64-setup.exe scripts/windows-diagnose.ps1 test-audio/*
```

Delete the pre-release (and its tag) once the testing is written up.

**The vendor public key.** The build script needs the public key the release packs are signed
with, or the packs won't import. It is not secret, and it's inside every release. To recover it,
download the release `.deb` and run
`strings -n 8 usr/bin/kindtech-transcribe-app | grep -A2 "BEGIN PUBLIC KEY"` on the binary inside it.

**Test audio.** These commands use the same invented script as `get-started.md`. Invented
content only: never a real recording.

```sh
mkdir -p test-audio && cd test-audio
cat > script.txt <<'EOF'
This is a practice recording for Folio. My name is Sam Taylor. We are talking about a made-up
housing case at 14 Elm Road. The tenant reported a leak in the kitchen on the third of March,
and the landlord replied two weeks later.
EOF
say -v Daniel -f script.txt -o speech.aiff
ffmpeg -y -i speech.aiff -c:a libmp3lame -q:a 4 speech.mp3                   # podcast-style mp3
ffmpeg -y -i speech.aiff -c:a aac -b:a 96k speech.m4a                         # phone voice memo
ffmpeg -y -f lavfi -i color=c=gray:s=640x360 -i speech.aiff -shortest \
  -c:v libx264 -c:a aac teams-style.mp4                                       # video with audio, like a Teams recording
ffmpeg -y -stream_loop -1 -i speech.aiff -t 3600 -c:a aac -b:a 64k one-hour.m4a  # 1 hour, for timing
rm speech.aiff
```

The hour-long file is the same few seconds of speech repeated. That's enough to time an import, but
not to judge accuracy.

## 2. Before installing: what this laptop is

Download `windows-diagnose.ps1` from the test pre-release. If Edge says it isn't commonly
downloaded, choose **Keep**. Open **Windows PowerShell** from the Start menu (not as
administrator), then:

```powershell
cd $HOME\Downloads
powershell -NoProfile -ExecutionPolicy Bypass -File .\windows-diagnose.ps1
```

It writes `folio-diagnostics-<time>\report.json` in Downloads and prints a summary: the spec, and
lines marked `[OK]`, `[WARN]`, `[FAIL]` or `[INFO]`. Then run it once more from an **administrator**
PowerShell. Both runs should show the same BitLocker state, read the way Folio reads it, without
admin rights. The `manage-bde` lines are only for comparison: Folio doesn't use it.

Write down from the summary:

- **Expected encryption warning.** The `BitLocker` line says whether Folio *should* show its
  yellow warning.
- **The tier.** The `usable memory` line says which tier Folio should show on **Models & settings**.
- **Anything marked `[FAIL]`**, such as S mode, a missing WebView2, or the microphone blocked by a
  policy. These explain failures later on.

If PowerShell refuses to run scripts even with `-ExecutionPolicy Bypass`, the organisation enforces
a policy. Record that as a finding: it's what IT-managed charity laptops look like.

## 3. As a first-time user: follow `get-started.md`

Follow [`get-started.md`](../get-started.md) word for word, as someone who has never seen Folio.
Don't fix anything from what you know. Note every step where:

- the screen doesn't say what the page says (wording, button names, order)
- you had to guess
- something took longer than the page suggests

Step 1 points at the latest release. Do it as written, so you see Edge's warnings for a real
download, but install the test build from the pre-release instead.

**Known in builds without the fixes** (main at c13a89c and earlier): choosing the outer folder
made by **Extract All** gives "rejected". The page tells people to open the inner folder. Check that this is clear enough.

## 4. Thorough testing

Work down the list. Record each result in the table in §6. "Expected" is what should happen; where
a known bug applies to builds without the fixes (main at c13a89c and earlier), it says so.

| # | Do this | Expected |
|---|---|---|
| 1 | Install the test build from the pre-release. | SmartScreen: **More info**, then **Run anyway**. Folio is in the Start menu. Note whether an administrator prompt appeared. |
| 2 | Import the speech pack, choosing the **outer** folder from Extract All. | Without the fix: "rejected". With it: imports. |
| 3 | Import the speech pack (inner folder), then the speaker pack. | Both show **✓ verified**. |
| 4 | **Models & settings › This computer** | Same tier, memory and CPU as the diagnostics. The microphone named is the current default. |
| 5 | **Import recordings**: choose `speech.mp3`, `speech.m4a` and `teams-style.mp4` together (hold Ctrl and click each), then **Transcribe 3 recordings**. Open the first while the others run. | They transcribe one at a time, and each says **Saved** as it finishes. Opening one doesn't stop the rest. All three are in **Transcripts**, and the text matches the script apart from small slips. |
| 6 | Import `one-hour.m4a`. Before starting, write down Folio's time estimate, then time it. | Note the estimate and the actual time. After 3 imports of a minute or more, Folio says its estimate is measured on this computer. |
| 7 | **Record** with the built-in microphone for 2 minutes, reading the script. | Text appears a few seconds behind. **Stop and create transcript** opens it. |
| 8 | Record with a USB or Bluetooth headset. Unplug it (or switch it off) mid-recording. | Recording carries on with the built-in microphone, or records silence for the gap. No crash, and the file plays to the end. |
| 9 | Turn off **Settings › Privacy & security › Microphone › Let desktop apps access your microphone**, then try to record. Turn it back on afterwards. | A clear error naming that setting. |
| 10 | Record for a minute or more, then end Folio in **Task Manager**. Reopen Folio. | A notice says the recording stopped at that time, and offers **Open transcript**, **Continue recording** and **Delete**. Open transcript takes seconds, and has everything that was said. Try it again with Continue recording: after Stop there is one transcript, with a line where Folio closed. |
| 11 | Start a recording, close the lid for a minute, then open it. | Write down what happens. There is no expected result yet. |
| 12 | Compare the yellow encryption warning with the expected result from §2. | Without the fix: the warning always shows, with "(could not derive a drive letter from path: .)". With it: it matches BitLocker. |
| 13 | In the editor, edit a word, then press Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z. | Undo and redo both work. |
| 14 | Export to DOCX and open it in Word, if it's installed. | It opens, shows the machine-draft disclaimer, and the speaker names are right. |
| 15 | **Settings › System › Display › Scale**: 125%, then 150%. | Folio's window fits on screen and nothing is cut off. |
| 16 | Repeat 3, 5 and 7 signed in as a **standard** (non-admin) user. | Same as for the admin account. |
| 17 | Plug in a USB or Bluetooth headset. On **Record**, open the **Microphone** list, choose the headset and record for 30 seconds. Then unplug it, go back to **Record** and record again. Plug it back in and open **Record** once more. | The list shows "System default (…)" first, then each microphone. The first recording uses the headset (its name shows while recording). Unplugged, the list shows the headset "(not connected)" with a warning, and recording uses the built-in microphone and says so. Plugged back in, the headset is chosen again without choosing it: Windows kept its id. |
| 18 | With the headset chosen, start recording with **Ctrl+Alt+R**, then unplug it mid-recording. | Recording uses the headset, then carries on with the built-in microphone and says so. The file plays to the end. |
| 19 | **Models & settings › Deleting recordings**: choose **Older than 7 days**. | With older recordings made in Folio, it asks "Delete N recordings now?" first; after deleting, their WAVs are gone from `library\recordings` in Folio's data folder, Transcripts shows **Deleted**, and opening one says "This recording was deleted". With none, it says "None needed deleting yet." Imported files are untouched either way. |
| 20 | Uninstall: **Settings › Apps › Installed apps › Folio › Uninstall**. Run the diagnostics again. | Record what's left behind: the install folder, and Folio's data folder (the diagnostics report says where). |

## 5. Speed, memory and network while Folio works

With Folio open, start the diagnostics in watch mode, then do the task:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\windows-diagnose.ps1 -Watch 900
```

It samples once a second: Folio's CPU, its memory, the laptop's free memory, and any network
connection from Folio or its WebView2 processes. It writes `watch.csv` and `watch-summary.json`.
Watch these:

1. **The one-hour import** (item 6). Use a longer `-Watch` if the import takes over 15 minutes.
2. **A 10-minute recording** (item 7).
3. **Busy laptop:** repeat 1 with a Teams call running (join a test meeting alone, camera off) and
   Edge open on 10 ordinary tabs.

**Expected:** no network connections at any point (the summary's last line), and Folio's peak
memory well under the free memory before the start. On an 8 GB laptop, record the least free
memory during run 3. That number decides whether the Essentials tier is safe.

The import times feed the placeholder estimates in `app/src-tauri/src/device.rs`
(`placeholder_minutes_per_hour`: Essentials 15, Standard 6, Copilot+ 4 minutes per hour of audio).

## 6. Bringing the results back

Zip every `folio-diagnostics-*` folder from Downloads and send them back. Git ignores them. They hold no transcript
text, recording names or user name, but don't commit them anyway: they describe someone's laptop.

Write the findings into a spike doc next to this one (`windows-app-test-<machine>.md`): the
machine summary from §2, the table below, and the watch summaries. Open an issue for each problem
and link it.

| # | Expected | Seen | Issue |
|---|---|---|---|
| | | | |
