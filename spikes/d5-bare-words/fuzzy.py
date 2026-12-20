"""D5 fuzzy arms: Handy's custom-word matching, ported, and a guarded version.

F0 is Handy's `apply_custom_words` as shipped (cjpais/Handy,
src-tauri/src/audio_toolkit/text.rs, MIT): n-grams of up to three words joined
without spaces, normalised Levenshtein distance, times 0.3 when the Soundex
codes match (the `natural` crate's Soundex), accepted under 0.18, and at most
25% (or 2 characters) length difference.

F1 is F0 with a guard for a transcript that is the record: never change a span
whose words are all ordinary words, never change a span shorter than 5 letters,
leave a name that is already right alone (also with an ending, as in "Arqit's"),
and never let a longer span take in a name that is already right ("to Duncan
Gibbs"). F2 is F1 without the Soundex boost: Soundex keeps four characters, so
long names collide ("duncanhughes" and "duncangibbs" are both d525).
F1 and F2 were written after F0's changes to the earnings references were
seen; ami-sdm's references are the held-out check. An ordinary word is a
lowercase entry of /usr/share/dict/words (Webster's, 1934) or a word the macOS
English spell checker knows (the `known` helper, built from known.swift and
named by $KNOWN), since the 1934 list lacks words such as "okay".

Usage:
  fuzzy.py results ARM names.txt IN.jsonl OUT.jsonl   rewrite each clip's hyp
  fuzzy.py refs ARM names.txt manifest.jsonl SET       change references; print each change
"""

import json
import os
import subprocess
import sys

THRESHOLD = 0.18
ORDINARY = {w.strip() for w in open("/usr/share/dict/words") if w.strip() and w[0].islower()}


def learn_ordinary(texts):
    """Add the words of `texts` that the macOS spell checker knows."""
    cores = sorted({match_key(w) for t in texts for w in t.split()} - ORDINARY - {""})
    known = os.environ.get("KNOWN")
    if not known:
        sys.exit("set KNOWN to the built known.swift helper")
    out = subprocess.run([known], input="\n".join(cores), capture_output=True, text=True, check=True)
    ORDINARY.update(out.stdout.split())


def names(path):
    for line in open(path, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            yield line


def match_key(word):
    return "".join(c.lower() for c in word if c.isalnum())


def ascii_alnum(key):
    return key != "" and all(c.isascii() and c.isalnum() for c in key)


def ascii_alpha(key):
    return key != "" and all(c.isascii() and c.isalpha() for c in key)


def levenshtein(a, b):
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]


def soundex_code(word):
    """The `natural` crate's Soundex: first character kept, then digits."""
    digit = {}
    for letters, d in (("bfpv", "1"), ("cgjkqsxz", "2"), ("dt", "3"), ("l", "4"),
                       ("mn", "5"), ("r", "6"), ("hw", "9")):
        for c in letters:
            digit[c] = d
    enc = [word[0]] + [digit.get(c, "0") for c in word[1:]]
    no_hw = [c for c in enc if c != "9"]
    deduped = [c for i, c in enumerate(no_hw) if i == 0 or c != no_hw[i - 1]]
    code = [c for c in deduped if c != "0"]
    return "".join((code + ["0"] * 4)[:4])


def punctuation(word):
    """(prefix, suffix) punctuation, as Handy's extract_punctuation."""
    start = next((i for i, c in enumerate(word) if c.isalnum()), len(word))
    end = next((i + 1 for i in range(len(word) - 1, -1, -1) if word[i].isalnum()), 0)
    return word[:start], (word[end:] if end < len(word) else "")


def preserve_case(original, replacement):
    if all(c.isupper() for c in original):
        return replacement.upper()
    if original[:1].isupper():
        return replacement[:1].upper() + replacement[1:]
    return replacement


def best_match(candidate, keys, soundex=True):
    if not ascii_alnum(candidate) or len(candidate) > 50:
        return None
    best, best_score = None, float("inf")
    for name, key in keys:
        max_len = max(len(candidate), len(key))
        if abs(len(candidate) - len(key)) > max(max_len * 0.25, 2.0):
            continue
        score = levenshtein(candidate, key) / max_len if max_len else 1.0
        if soundex and ascii_alpha(candidate) and ascii_alpha(key) and soundex_code(candidate) == soundex_code(key):
            score *= 0.3
        if score < THRESHOLD and score < best_score:
            best, best_score = name, score
    return (best, best_score) if best else None


def already_right(key, name_keys):
    """A name as written, or with a short ending ("arqits")."""
    return any(key == k or (key.startswith(k) and len(key) - len(k) <= 2) for k in name_keys)


def guarded(span_words, candidate, name_keys):
    """F1/F2: whether the guard lets this span be changed."""
    if len(candidate) < 5:
        return False
    cores = [match_key(w) for w in span_words]
    if all(c in ORDINARY or c.rstrip("s") in ORDINARY for c in cores if c):
        return False
    n = len(span_words)
    for size in range(1, n):
        for start in range(n - size + 1):
            if already_right("".join(cores[start : start + size]), name_keys):
                return False
    return True


def apply(text, name_list, arm):
    keys = [(n, match_key(n)) for n in name_list if ascii_alnum(match_key(n))]
    name_keys = [k for _, k in keys]
    guard = arm in ("F1", "F2")
    words = text.split()
    out, changes, i = [], [], 0
    while i < len(words):
        best = None
        for n in (3, 2, 1):
            if i + n > len(words):
                continue
            span = words[i : i + n]
            if any(punctuation(w)[1] for w in span[:-1]):
                continue
            candidate = "".join(match_key(w) for w in span)
            if guard and already_right(candidate, name_keys):
                best = (n, None, 0.0)  # keep it as written
                break
            m = best_match(candidate, keys, soundex=arm != "F2")
            if m is None or (guard and not guarded(span, candidate, name_keys)):
                continue
            if best is None or m[1] < best[2]:
                best = (n, m[0], m[1])
        if best is None:
            out.append(words[i])
            i += 1
            continue
        n, name, _ = best
        span = words[i : i + n]
        if name is None:
            out.extend(span)
            i += n
            continue
        prefix, suffix = punctuation(span[0])[0], punctuation(span[-1])[1]
        new = prefix + preserve_case(span[0], name) + suffix
        if new != " ".join(span):
            changes.append((" ".join(span), new))
        out.append(new)
        i += n
    return " ".join(out), changes


def rewrite_results(arm, names_path, src, dst):
    name_list = list(names(names_path))
    rows = [json.loads(line) for line in open(src, encoding="utf-8")]
    if arm in ("F1", "F2"):
        learn_ordinary(r["hyp"] for r in rows if r.get("kind") == "clip")
    total = 0
    with open(dst, "w", encoding="utf-8") as f:
        for row in rows:
            if row.get("kind") == "run":
                row["tag"] = f"{row['tag']}_{arm}"
            elif row.get("kind") == "clip":
                row["hyp"], changes = apply(row["hyp"], name_list, arm)
                total += len(changes)
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    print(f"{arm}: {total} change(s) -> {dst}")


def change_references(arm, names_path, manifest, set_name):
    name_list = list(names(names_path))
    refs = [c for c in map(json.loads, open(manifest, encoding="utf-8")) if c["set"] == set_name]
    if arm in ("F1", "F2"):
        learn_ordinary(c["reference"] for c in refs)
    clips = changes = 0
    for clip in refs:
        clips += 1
        _, found = apply(clip["reference"], name_list, arm)
        for old, new in found:
            changes += 1
            print(f"  {clip['id']}: {old!r} -> {new!r}")
    print(f"{arm} on {set_name} references: {changes} change(s) in {clips} clip(s)")


if __name__ == "__main__":
    mode, arm = sys.argv[1], sys.argv[2]
    if mode == "results":
        rewrite_results(arm, *sys.argv[3:6])
    else:
        change_references(arm, *sys.argv[3:6])
