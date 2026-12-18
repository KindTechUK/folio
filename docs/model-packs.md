# Model packs

The app never bundles raw model weights. Instead it loads **signed model packs** and
verifies them **fail-closed** before use. This keeps the binary small, lets models be
updated independently, and gives IT/compliance a clear provenance trail.

## What a pack is

A pack is a directory of two files:

```
<pack-name>/
├── manifest.json   # metadata + sha256 + ed25519 signature
└── weights.bin     # a zip of the model files, laid out as the engine expects
```

`manifest.json` carries nine fields: `id`, `version`, `engine`, `engine_min_version`,
`task`, `license`, `attribution`, `sha256`, and `signature`.

`task` is one of `asr`, `diarization` or `llm`; `engine` is one of `sherpa-onnx`,
`whisper.cpp` or `llama.cpp`. `llm` and `llama.cpp` go together: an `llm` pack on
another engine, or another task on `llama.cpp`, is rejected. Packs are hashed and
extracted as streams, so a multi-GB pack never has to fit in memory.

### Language-model packs (`task: "llm"`)

An LLM pack carries one GGUF file for the `llama.cpp` engine. The signer stores
`.gguf` files in the zip **uncompressed** (they are already quantised; Deflate
would cost minutes of CPU for almost nothing), and everything else Deflated as
before. The app resolves an LLM pack separately from speech packs: speech
resolution skips LLM packs without hashing them, and `resolve_verified_llm`
(`app/src-tauri/src/models.rs`) returns the GGUF path only from a verified
`task: "llm"` pack, failing closed otherwise. Nothing in the app calls it yet; it
is groundwork for local notes (P2), measured in spike S5
([`spikes/s5-llm-packaging.md`](spikes/s5-llm-packaging.md)).

The `llama.cpp` engine version is llama.cpp's own release version (it uses semver
since v0.6.0). The signer and the conformance fixtures record **0.6.0**: the
llama.cpp commit `d812350` that `llama-cpp-sys-2 =0.1.161` vendors. An LLM pack
should set `--engine-min-version 0.6.0` until a newer llama.cpp is linked. The app
links no llama.cpp yet, so its engine map leaves it out and it lists an imported
LLM pack as "engine not supported by this build" until P2 adds it.

## How verification works

When you import a pack (or at transcription time), the verifier checks, in order, and
**stops at the first failure**:

1. **Structure** — required fields, types, semver format, `sha256` is 64 lowercase hex.
2. **Integrity** — `sha256(weights.bin)` matches the manifest (constant-time compare).
3. **Signature** — an **ed25519** signature over the canonicalized manifest, verified
   against the **vendor public key compiled into the app**.
4. **Engine gate** — the pack's `engine_min_version` must be ≤ the app's engine version.

The verifier (`modelpack/`, Rust) is a byte-for-byte mirror of the TypeScript oracle
(`core/src/modelpack.ts`); a cross-language conformance test keeps them identical.

## The trust key

The app trusts exactly **one** vendor public key, injected at **compile time**:

```rust
// app/src-tauri/src/models.rs
fn vendor_pubkey_pem() -> &'static str {
    option_env!("VENDOR_PUBKEY_SPKI_PEM").unwrap_or(DEV_TEST_PUBKEY_SPKI_PEM)
}
```

The test-key fallback applies to debug/test builds only: `build.rs` fails a release build
if `VENDOR_PUBKEY_SPKI_PEM` is missing, invalid, or equal to the committed test key.

So packs only verify in an app built with the **matching** public key. The official
releases sign packs with the project's private key and compile the matching public key
into the app (both stored as CI secrets — `MODELPACK_SIGNING_KEY` and
`VENDOR_PUBKEY_SPKI_PEM`). If you build the app yourself with your own key, sign your
packs with the corresponding private key.

## Packs shipped with each release

Built by [`scripts/build-model-packs.sh`](https://github.com/KindTechUK/folio/blob/main/scripts/build-model-packs.sh)
from upstream [k2-fsa/sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) weights:

| Pack id | task | contents | license |
|---------|------|----------|---------|
| `asr-parakeet-tdt-0.6b-v2` | asr | NVIDIA Parakeet-TDT-0.6B-v2 (int8, default) + Silero VAD | CC-BY-4.0 (VAD: MIT) |
| `asr-whisper-small.en` | asr | Whisper small.en (int8) + Silero VAD | MIT |
| `asr-whisper-medium.en` | asr | Whisper medium.en (int8) + Silero VAD | MIT |
| `diarization-pyannote-campplus` | diarization | pyannote segmentation-3.0 + 3D-Speaker CAM++ | MIT AND Apache-2.0 |

The speaker pack needs an app with sherpa-onnx 2.0.4 or newer. Folio v0.2.1 and earlier refuse it
and ask for an update, because their settings for telling voices apart don't suit this model.

The full installers include `asr-parakeet-tdt-0.6b-v2` and `diarization-pyannote-campplus`,
unzipped, in the app's resources (`included-models/`). On first launch the app copies each
one into its packs folder through a hidden staging folder, verifies the copy and only then
moves it into place, so the packs survive an update with the app-only installer. It skips a
pack whose folder already holds the copy it came with, or a verified pack of the same or a newer
version, so a pack you imported from a newer release stays, and one that's lost its weights is
replaced. A copy that doesn't verify is deleted, as an import is. Models &
settings marks the packs it copied as **Came with Folio**. For a dev build, set
`KINDTECH_INCLUDED_PACKS_DIR` to a folder of unzipped packs to do the same.

No LLM pack ships yet. The candidate from spike S5 is `llm-qwen3-4b-instruct-2507`
(Qwen3-4B-Instruct-2507, Q4_0 GGUF from `unsloth/Qwen3-4B-Instruct-2507-GGUF`,
Apache-2.0, about 2.4 GB).

Upstream weights are fetched file by file from the sherpa-onnx Hugging Face repositories
(`csukuangfj/…`) at fixed revisions — ungated, no token — except Silero VAD, which comes
from the `asr-models` release tag of k2-fsa/sherpa-onnx (no sherpa-onnx Hugging Face
repository holds the same bytes). The build script checks each download against the SHA-256 pinned in
[`scripts/modelpack-assets.sha256`](https://github.com/KindTechUK/folio/blob/main/scripts/modelpack-assets.sha256).

Indicative CPU speed (5-minute English conversation, Apple Silicon, 4 threads, int8):
Whisper `small.en` ran at a real-time factor of ~0.11 and `medium.en` at ~0.36;
Parakeet is roughly 6× faster than `small.en` and is the only one with native word
timestamps. Diarization adds ~0.05 RTF. Automatic speaker counting still finds too many
speakers in group meetings, though fewer than it did: 7 labels for 4 people in two whole AMI
meetings, down from 15 and 11. Give the expected speaker count when you know it.

## Build & sign your own

```bash
# 1. One-time: generate a keypair.
cargo run --manifest-path tools/modelpack-sign/Cargo.toml -- keygen --out-dir keys

# 2. Sign a pack from a directory laid out as the engine expects, e.g.
#    <models>/sherpa-onnx-whisper-small.en/{small.en-encoder,small.en-decoder}.int8.onnx
#    <models>/sherpa-onnx-whisper-small.en/small.en-tokens.txt
#    <models>/silero_vad.onnx
cargo run --manifest-path tools/modelpack-sign/Cargo.toml -- pack \
  --model-dir <models> --out asr-whisper-small.en --key keys/private.pkcs8.pem \
  --id asr-whisper-small.en --version 1.0.0 \
  --engine sherpa-onnx --engine-min-version 1.13.2 \
  --task asr --license MIT \
  --attribution "OpenAI Whisper small.en + Silero VAD"

# 3. Run the app trusting your key, then import the pack via the Models screen.
(cd app && VENDOR_PUBKEY_SPKI_PEM="$(cat ../keys/public.spki.pem)" npm run tauri dev)
```

An LLM pack is signed the same way, from a directory holding the one GGUF:

```bash
cargo run --release --manifest-path tools/modelpack-sign/Cargo.toml -- pack \
  --model-dir <dir-with-the-gguf> --out llm-qwen3-4b-instruct-2507 --key keys/private.pkcs8.pem \
  --id llm-qwen3-4b-instruct-2507 --version 1.0.0 \
  --engine llama.cpp --engine-min-version 0.6.0 \
  --task llm --license Apache-2.0 \
  --attribution "Qwen3-4B-Instruct-2507 by the Qwen Team, Alibaba Cloud (Apache-2.0)"
```

The `pack` command builds the pack in staging files and self-verifies it before
replacing `weights.bin` and `manifest.json`, so a pack that's produced is guaranteed
to pass the in-app verifier (with the matching key), and a failed rebuild leaves the
previous pack as it was. `--out` must be outside `--model-dir`. To check an existing pack:

```bash
cargo run --manifest-path tools/modelpack-sign/Cargo.toml -- verify \
  --pack asr-whisper-small.en --pubkey keys/public.spki.pem
```

The reusable [`scripts/build-model-packs.sh`](https://github.com/KindTechUK/folio/blob/main/scripts/build-model-packs.sh)
downloads the upstream weights and builds all four release packs in one go:

```bash
VERSION=1.0.0 KEY=keys/private.pkcs8.pem OUT=dist-packs bash scripts/build-model-packs.sh
```
