"""D5 scores: names right, names inserted and speed, for each results file.

- Names right: on earnings22-long, for each call and each of its own names in
  names.txt, min(times in the reference, times in the hypothesis), summed, over
  the times in the references. Words match whole, any case, with punctuation
  and a possessive 's stripped.
- Δ against the baseline: a paired bootstrap over (call, name) pairs, 10,000
  draws, fixed seed, 95% percentile interval.
- Names inserted: for every listed name, times in the hypothesis beyond the
  reference, on any set.
- RTF: decode seconds over audio seconds, from the clip rows.

WER comes from `asr-bench report`, which uses the leaderboard's scorer.

Usage: python3 score.py names.txt manifest.jsonl BASELINE.jsonl OTHER.jsonl...
"""

import json
import random
import re
import sys
import unicodedata


def tokens(text):
    text = unicodedata.normalize("NFKC", text).replace("’", "'").lower()
    out = []
    for t in re.findall(r"[\w']+", text):
        t = t.strip("'")
        if t.endswith("'s"):
            t = t[:-2]
        if t:
            out.append(t)
    return out


def count(name, toks):
    n = len(name)
    return sum(1 for i in range(len(toks) - n + 1) if toks[i : i + n] == name)


def load_names(path):
    """{call: [name tokens]} and every name's tokens."""
    by_call, call, every = {}, None, []
    for line in open(path, encoding="utf-8"):
        line = line.strip()
        header = re.match(r"# (\S+) \(", line)
        if header:
            call = header.group(1)
            by_call[call] = []
        elif line and not line.startswith("#"):
            by_call[call].append(tokens(line))
            every.append(tokens(line))
    return by_call, every


def load_results(path):
    tag, clips = None, []
    for line in open(path, encoding="utf-8"):
        row = json.loads(line)
        if row.get("kind") == "run":
            tag = row["tag"]
        elif row.get("kind") == "clip":
            clips.append(row)
    return tag, clips


def score(path, refs, by_call, every):
    tag, clips = load_results(path)
    pairs = {}  # (call, name) -> (ref count, right)
    inserted = audio = decode = 0.0
    for clip in clips:
        ref, hyp = tokens(refs[clip["id"]]), tokens(clip["hyp"])
        call = clip["id"].split("/", 1)[1]
        for name in by_call.get(call, []) if clip["id"].startswith("earnings22-long/") else []:
            r, h = count(name, ref), count(name, hyp)
            pairs[(call, " ".join(name))] = (r, min(r, h))
        for name in every:
            inserted += max(0, count(name, hyp) - count(name, ref))
        audio += float(clip["audio_s"])
        decode += float(clip["decode_s"])
    return {"tag": tag, "pairs": pairs, "inserted": int(inserted), "rtf": decode / audio if audio else None}


def bootstrap(base, other, draws=10_000, seed=5):
    keys = [k for k, (r, _) in base.items() if r > 0]
    rng = random.Random(seed)
    deltas = []
    for _ in range(draws):
        pick = [rng.choice(keys) for _ in keys]
        total = sum(base[k][0] for k in pick)
        deltas.append((sum(other[k][1] for k in pick) - sum(base[k][1] for k in pick)) / total)
    deltas.sort()
    return deltas[int(0.025 * draws)], deltas[int(0.975 * draws) - 1]


def main(names_path, manifest, *paths):
    refs = {c["id"]: c["reference"] for c in map(json.loads, open(manifest, encoding="utf-8"))}
    by_call, every = load_names(names_path)
    rows = [score(p, refs, by_call, every) for p in paths]
    base = rows[0]
    print("| run | names right | Δ vs baseline [95%] | names inserted | RTF |")
    print("|---|--:|--:|--:|--:|")
    for row in rows:
        pairs = row["pairs"]
        total = sum(r for r, _ in pairs.values())
        right = sum(g for _, g in pairs.values())
        names_cell = f"{right}/{total} ({100 * right / total:.0f}%)" if total else "–"
        if row is base or not total:
            delta = "baseline" if row is base else "–"
        else:
            lo, hi = bootstrap(base["pairs"], pairs)
            d = (right - sum(g for _, g in base["pairs"].values())) / total
            delta = f"{100 * d:+.1f} [{100 * lo:+.1f}, {100 * hi:+.1f}]"
        rtf = f"{row['rtf']:.3f}" if row["rtf"] is not None else "–"
        print(f"| {row['tag']} | {names_cell} | {delta} | {row['inserted']} | {rtf} |")


if __name__ == "__main__":
    main(*sys.argv[1:])
