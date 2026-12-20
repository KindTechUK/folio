#!/bin/bash
# D5 runs: Parakeet v2 at the app's segmentation (energy:15/5), greedy and
# beam 4, then beam 4 with hotwords.txt at three scores. Results go to
# $OUT (default ~/folio-bench-results/d5). Needs a release asr-bench ($B),
# FOLIO_MODELS_DIR and the bench pack ($P).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
B="${B:?path to a release asr-bench}"
P="${P:-$HOME/folio-bench-pack}"
OUT="${OUT:-$HOME/folio-bench-results/d5}"
mkdir -p "$OUT"
for set in earnings22-long earnings22 ami-ihm; do
  run() { nice -n 10 "$B" run --pack "$P" --set "$set" --segmenter energy:15/5 --out "$OUT" "$@"; }
  run --decoding greedy
  run --decoding beam:4
  for score in 1.0 2.0 3.0; do
    run --decoding beam:4 --hotwords "$here/hotwords.txt" --hotwords-score "$score"
  done
done
