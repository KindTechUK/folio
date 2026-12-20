"""Candidate names for D5, from the earnings22-long references only.

A candidate is a capitalised word (or a run of them) that isn't at the start
of a sentence, appears at least twice in its call, and whose words aren't all
ordinary words (lowercase entries of /usr/share/dict/words). The list is then
pruned by hand into names.txt. Hypotheses are never read here.

Usage: python3 -I candidates.py ~/folio-bench-pack/manifest.jsonl
"""

import collections
import json
import re
import sys

DICT = {w.strip() for w in open("/usr/share/dict/words") if w.strip() and w[0].islower()}


def ordinary(word: str) -> bool:
    w = word.lower()
    return w in DICT or w.rstrip("s") in DICT


def runs(text: str):
    """Capitalised runs that don't start a sentence."""
    tokens = re.findall(r"[\w'’-]+|[.?!]", text)
    out, run, sentence_start = [], [], True
    for tok in tokens:
        if tok in ".?!":
            if run:
                out.append(run)
            run, sentence_start = [], True
            continue
        if tok[:1].isupper() and not sentence_start:
            run.append(tok.strip("'’"))
        else:
            if run:
                out.append(run)
            run = []
        sentence_start = False
    if run:
        out.append(run)
    return out


def main(manifest: str) -> None:
    for line in open(manifest):
        clip = json.loads(line)
        if clip["set"] != "earnings22-long":
            continue
        counts = collections.Counter()
        for run in runs(clip["reference"]):
            for n in range(1, min(3, len(run)) + 1):
                for i in range(len(run) - n + 1):
                    words = run[i : i + n]
                    if not all(ordinary(w) for w in words):
                        counts[" ".join(words)] += 1
        picks = [(w, c) for w, c in counts.most_common() if c >= 2]
        print(f"# {clip['id']}")
        print("  " + ", ".join(f"{w} ({c})" for w, c in picks))


if __name__ == "__main__":
    main(sys.argv[1])
