"""Write names.txt as Parakeet tokens, the form sherpa-onnx takes as is.

sherpa-onnx's EncodeHotwords (v2.0.4, csrc/utils.cc) uses a line as it is
when it starts with a word-start piece and every piece is in tokens.txt.
Without that it needs a bpe_vocab, which Parakeet doesn't ship, and plain
words are skipped.

Each word is split the way SentencePiece BPE does it: start from characters
(with "▁" before the word), then keep merging the adjacent pair whose join is
the earliest piece in tokens.txt (pieces are numbered in merge order).

Usage: python3 -I tokenise.py tokens.txt names.txt > hotwords.txt
"""

import sys


def load_tokens(path):
    ranks = {}
    for line in open(path, encoding="utf-8"):
        piece, idx = line.rstrip("\n").rsplit(" ", 1)
        ranks[piece] = int(idx)
    return ranks


def bpe(word, ranks):
    symbols = ["▁"] + list(word)
    while True:
        best = None
        for i in range(len(symbols) - 1):
            joined = symbols[i] + symbols[i + 1]
            rank = ranks.get(joined)
            if rank is not None and (best is None or rank < best[0]):
                best = (rank, i)
        if best is None:
            return symbols
        i = best[1]
        symbols[i : i + 2] = [symbols[i] + symbols[i + 1]]


def names(path):
    for line in open(path, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            yield line


def main(tokens_path, names_path):
    ranks = load_tokens(tokens_path)
    failed = 0
    for name in names(names_path):
        pieces = [p for word in name.split() for p in bpe(word, ranks)]
        missing = [p for p in pieces if p not in ranks]
        if missing:
            failed += 1
            print(f"cannot encode {name!r}: {missing}", file=sys.stderr)
            continue
        print(" ".join(pieces))
    if failed:
        print(f"{failed} name(s) left out", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
