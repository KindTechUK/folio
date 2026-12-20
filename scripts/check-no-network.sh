#!/usr/bin/env bash
# check-no-network.sh — the zero-egress guard rail.
#
# Fails (non-zero exit) if ANY known networking crate appears in the LINKED
# dependency graph of the hardened app or the engine. The product's core
# commercial differentiator is that outbound network is absent BY CONSTRUCTION.
# This script proves it locally; the `gate` job in .github/workflows/ci.yml runs
# the same check in CI.
#
# Scope / allowlist note:
#   sherpa-onnx's build script downloads prebuilt C libs at BUILD time
#   (a one-time dev fetch, controllable via SHERPA_ONNX_LIB_DIR — see
#   engine/README.md). That is a build-script fetch, NOT a linked network crate,
#   and NOT client/runtime egress, so it is intentionally OUT of this gate's
#   scope. This gate targets *linked* runtime dependencies via `cargo tree`.
#
# Usage:  bash scripts/check-no-network.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_MANIFEST="$REPO_ROOT/app/src-tauri/Cargo.toml"
ENGINE_MANIFEST="$REPO_ROOT/engine/Cargo.toml"
MODELPACK_MANIFEST="$REPO_ROOT/modelpack/Cargo.toml"
SPIKE_LLAMA_MANIFEST="$REPO_ROOT/spikes/s5-llama/Cargo.toml"
SPIKE_CALL_MANIFEST="$REPO_ROOT/spikes/s8-call-capture/Cargo.toml"

# Denylist: HTTP/WebSocket clients, TLS stacks, and Tauri plugins that open
# network connections or external URLs. Matched as whole crate names at the
# start of a `cargo tree --prefix none` line followed by a space (so `hyper`
# matches `hyper v1.x` but not `hyper-util`, which is listed separately).
DENYLIST=(
  reqwest
  hyper
  hyper-util
  h2
  tungstenite
  tokio-tungstenite
  native-tls
  rustls
  openssl
  ureq
  isahc
  surf
  attohttpc
  curl
  tauri-plugin-http
  tauri-plugin-updater
  tauri-plugin-websocket
  tauri-plugin-upload
  tauri-plugin-deep-link
  tauri-plugin-aptabase
  aptabase
)

# Build a single ERE alternation anchored at the crate-name position.
PATTERN="^($(IFS='|'; echo "${DENYLIST[*]}"))( |\$)"

FAIL=0

scan() {
  local label="$1"; shift
  local manifest="$1"; shift
  # Remaining args are extra `cargo tree` flags (e.g. --features hardened).
  echo "== Scanning: $label =="
  local tree
  if ! tree="$(cargo tree --manifest-path "$manifest" -e normal --prefix none "$@")"; then
    echo "ERROR: cargo tree failed for $label" >&2
    FAIL=1
    return
  fi
  # Normalize: strip the trailing " (*)" dedup markers cargo emits.
  local offenders
  offenders="$(printf '%s\n' "$tree" | sed 's/ (\*)$//' | sort -u | grep -E "$PATTERN" || true)"
  if [[ -n "$offenders" ]]; then
    echo "  NETWORK CRATE(S) FOUND:" >&2
    printf '%s\n' "$offenders" | sed 's/^/    - /' >&2
    FAIL=1
  else
    echo "  OK — no network crates."
  fi
}

# Some of the app's dependencies are for Windows or macOS only, and `cargo tree`
# shows one platform at a time, so scan each one Folio ships on, whatever this
# runs on. (Not `--target all`: that adds Android and iOS, where Tauri itself
# depends on reqwest. Folio is never built for those.)
for target in x86_64-pc-windows-msvc aarch64-apple-darwin x86_64-unknown-linux-gnu; do
  scan "app/src-tauri (default features, $target)"    "$APP_MANIFEST" --target "$target"
  scan "app/src-tauri (--features hardened, $target)" "$APP_MANIFEST" --target "$target" --features hardened
  # Spike S8's dev-only call capture (sonora, the process tap's bindings).
  scan "app/src-tauri (--features hardened,call-capture-spike, $target)" "$APP_MANIFEST" --target "$target" --features hardened,call-capture-spike
done
scan "engine (default features)"          "$ENGINE_MANIFEST"
# The model-pack verification crate runs at the Rust trust boundary and must be
# network-free too (ed25519-dalek/sha2/serde have no network deps).
scan "modelpack (default features)"        "$MODELPACK_MANIFEST"
# Spike S5: llama.cpp (llama-cpp-2) linked next to the engine. `--target all`
# because llama-cpp-2 pulls extra llama-cpp-sys-2 features on Apple Silicon
# only, and `cargo tree` otherwise shows the host platform's graph alone.
# llama.cpp's own CMake build is outside `cargo tree`; see
# docs/spikes/s5-llm-packaging.md for how that was checked.
scan "spikes/s5-llama (llama.cpp + engine, all targets)" "$SPIKE_LLAMA_MANIFEST" --target all
# Spike S8: the echo bench and tap probe (sonora, cpal, the engine).
scan "spikes/s8-call-capture (all targets)" "$SPIKE_CALL_MANIFEST" --target all

echo
if [[ "$FAIL" -ne 0 ]]; then
  echo "FAIL: zero-egress gate tripped — a network crate is in the dependency graph." >&2
  exit 1
fi
echo "PASS: zero-egress gate clean — no network crates in app, engine, modelpack, or the S5 and S8 spikes."
exit 0
