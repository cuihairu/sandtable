#!/usr/bin/env python3
"""Mechanical proof that changes are comment-only.

For every changed `*.rs` file between two revisions (default: HEAD vs
working tree), masks all comment spans with the shared lexer and compares
the remaining code whitespace-normalized. Any non-comment difference is
reported; exit 1.

Usage: verify_comment_only.py [OLD_REV] [NEW_REV]
       (default OLD_REV=HEAD, NEW_REV=working tree)
"""
from __future__ import annotations

import re
import subprocess
import sys

from rust_comment_lexer import comment_spans


def strip_comments(src: str) -> str:
    chars = list(src)
    for start, end in comment_spans(src):
        for k in range(start, min(end, len(chars))):
            if chars[k] != "\n":
                chars[k] = " "
    # Collapse ALL whitespace (including newlines): translations may rewrap
    # comments, changing line counts; only the code token stream must match.
    return re.sub(r"\s+", " ", "".join(chars)).strip()


def main() -> int:
    old_rev = sys.argv[1] if len(sys.argv) > 1 else "HEAD"
    new_rev = sys.argv[2] if len(sys.argv) > 2 else ""

    def show(rev: str, path: str) -> str:
        return subprocess.run(
            ["git", "show", f"{rev}:{path}"],
            capture_output=True, text=True, check=True,
        ).stdout

    if new_rev:
        files = subprocess.run(
            ["git", "diff", "--name-only", old_rev, new_rev, "--", "*.rs"],
            capture_output=True, text=True, check=True,
        ).stdout.splitlines()
        pairs = [(path, show(old_rev, path), show(new_rev, path)) for path in files]
    else:
        files = subprocess.run(
            ["git", "diff", "--name-only", old_rev, "--", "*.rs"],
            capture_output=True, text=True, check=True,
        ).stdout.splitlines()
        pairs = []
        for path in files:
            with open(path, "r", encoding="utf-8") as f:
                pairs.append((path, show(old_rev, path), f.read()))

    bad = 0
    for path, old, new in pairs:
        o, n_ = strip_comments(old), strip_comments(new)
        if o != n_:
            bad += 1
            print(f"NOT comment-only: {path}")
            for k in range(min(len(o), len(n_))):
                if o[k] != n_[k]:
                    print(f"  first diff at char {k}: ...{o[max(0, k-40):k+40]!r} vs ...{n_[max(0, k-40):k+40]!r}")
                    break
            if len(o) != len(n_):
                print(f"  length {len(o)} -> {len(n_)}")
    if bad:
        print(f"\nverify: {bad} file(s) with non-comment changes")
        return 1
    print(f"verify: OK — {len(pairs)} changed rs file(s), code identical after comment strip")
    return 0


if __name__ == "__main__":
    sys.exit(main())
