# Install

This is the technical guide. For step-by-step instructions with no terminal commands,
see [Get started](get-started.md).

## 1. Download the app

Grab the installer for your OS from the
[**Releases**](https://github.com/KindTechUK/folio/releases) page. Each OS has two:

| OS | Full installer (includes the models) | App only (for updates) |
|----|-------|-------|
| macOS (Apple Silicon) | `Folio_<version>_aarch64.dmg` | `Folio_<version>_aarch64_app-only.dmg` |
| Windows x64 | `Folio_<version>_x64-setup.exe` (NSIS) | `Folio_<version>_x64-setup_app-only.exe` |
| Linux x64 | `Folio_<version>_amd64.AppImage` or `.deb` | `Folio_<version>_amd64_app-only.AppImage` or `.deb` |

The **full installer** includes the signed Parakeet speech pack and the speaker-labels
pack (about 510 MB between them). On first launch the app verifies them and copies them
into its packs folder, so it can transcribe straight away. It's the only file a computer
needs, so for machines without internet access, copy it from a USB drive or a file share.
The app never uses the network, during install or after.

The **app-only installer** leaves the packs out. The app keeps the packs it already has
when it's updated, so use it for updates, unless the release notes say a release changes
the speech model or the speaker-labels pack. On a new machine, it needs a pack imported
(step 2).

!!! note "Updating from v0.2.1 or earlier"

    Those versions came with a speaker-labels pack that often puts speech under the wrong
    speaker. The full installer replaces it. If you update with the app-only installer,
    replace it yourself: download `diarization-pyannote-campplus.zip` from the new release,
    open **Models & settings**, click **Choose a different file…** under **Speech model**
    and pick the `.zip`. Folio recognises it as the speaker-labels pack, and your speech
    model stays as it is.

There is no build for Intel Macs yet.

### First-launch notes (unsigned builds)

The releases are currently **not code-signed/notarized**, so the OS will warn on first
launch. This is expected.

=== "macOS"

    Gatekeeper blocks unsigned apps. Either right-click the app → **Open** → **Open**, or
    clear the quarantine attribute:

    ```bash
    xattr -dr com.apple.quarantine "/Applications/Folio.app"
    ```

=== "Windows"

    SmartScreen shows "Windows protected your PC". Click **More info → Run anyway**.

=== "Linux"

    Make the AppImage executable: `chmod +x *.AppImage`, then run it. The `.deb`
    installs with `sudo apt install ./*.deb`.

## 2. Import a model pack (optional)

The full installer already includes Parakeet and the speaker-labels pack. Import a pack
if you installed the app-only file on a new machine. Folio uses Parakeet whenever it has
it, so a Whisper pack only takes over on a machine set up with the app-only file and no
Parakeet pack. From the same release, download the packs you need (each is a `.zip` of
`manifest.json` + `weights.bin`):

| Pack | Use it for | Download |
|------|-----------|----------|
| `asr-parakeet-tdt-0.6b-v2` | Transcription — **default, recommended** (English, fastest on CPU) | ~480 MB |
| `asr-whisper-small.en` | Transcription (Whisper alternative) | ~230 MB |
| `asr-whisper-medium.en` | Transcription (Whisper, slower, more accurate than small.en) | ~585 MB |
| `diarization-pyannote-campplus` | Speaker labels (optional) | ~33 MB |

The Parakeet pack is published from v0.2.0 onwards. The app uses Parakeet when it is
installed, otherwise `small.en`, then `medium.en`.

Then:

1. Leave the `.zip` files as they are: there's nothing to unzip.
2. Open the app's **Models & settings** screen, click **Choose the file…** (or **Add speaker
   labels…** for the diarization pack) and pick the `.zip`.
3. The app verifies the pack (signature + checksum + engine-version gate) and shows
   **Speech model added** — or a rejection reason if it fails. Nothing is installed unless
   it verifies.

You need **one ASR pack** (Parakeet recommended). Add the diarization pack only if you
will use *Detect and label speakers*. Verify downloads against `SHA256SUMS` from the
release:

```bash
sha256sum -c --ignore-missing SHA256SUMS            # Linux / Windows (Git Bash)
shasum -a 256 -c --ignore-missing SHA256SUMS        # macOS
```

## 3. Transcribe

Open an audio file and transcribe. To label speakers, tick *Detect and label speakers*
(optionally giving the expected number of speakers). Everything runs
locally on CPU — you can do it in airplane mode. See
[Privacy & security](privacy-security.md) for the guarantees, or
[Model packs](model-packs.md) to build your own.
