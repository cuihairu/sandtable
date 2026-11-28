#!/usr/bin/env python3
"""Shared Rust lexer: extracts comment spans from Rust source.

Understands line comments (`//`, `///`, `//!`), nested block comments
(`/* ... */`), string literals with escapes, raw strings (`r#"..."#`),
char literals vs lifetimes. Returns comment spans so both the CJK gate
and the comment-only verifier share one implementation.
"""
from __future__ import annotations

CJK_RANGES = ((0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xF900, 0xFAFF))
ALLOW_MARK = "i18n-allow"


def has_cjk(text: str) -> bool:
    return any(lo <= ord(ch) <= hi for ch in text for lo, hi in CJK_RANGES)


def comment_spans(src: str) -> list[tuple[int, int]]:
    """Return [(start_offset, end_offset)] for every comment span."""
    spans: list[tuple[int, int]] = []
    i, n = 0, len(src)
    in_line_comment = False
    lc_start = 0
    in_block = False
    block_depth = 0
    bc_start = 0
    str_depth = 0  # >0: inside raw string with this many hashes
    hash_run = 0
    in_string = False
    in_char = False

    def is_ident_char(c: str) -> bool:
        return c.isalnum() or c == "_"

    def prev_significant(idx: int) -> str:
        j = idx - 1
        while j >= 0 and src[j] in " \t\r\n":
            j -= 1
        return src[j] if j >= 0 else ""

    while i < n:
        c = src[i]

        if in_line_comment:
            if c == "\n" or i == n - 1:
                end = i if c == "\n" else n
                spans.append((lc_start, end))
                in_line_comment = False
            i += 1
            continue

        if in_block:
            if c == "/" and i + 1 < n and src[i + 1] == "*":
                block_depth += 1
                i += 2
                continue
            if c == "*" and i + 1 < n and src[i + 1] == "/":
                block_depth -= 1
                if block_depth == 0:
                    spans.append((bc_start, i + 2))
                    in_block = False
                    i += 2
                    continue
            i += 1
            continue

        if str_depth > 0:
            # Raw strings close with `"` followed by exactly str_depth hashes
            # (e.g. r#"..."#), so count the hash run after a closing quote.
            if c == '"':
                j = i + 1
                while j < n and src[j] == "#":
                    j += 1
                if j - (i + 1) == str_depth:
                    str_depth = 0
                    i = j
                    continue
            i += 1
            continue

        if in_string:
            if c == "\\":
                i += 2
                continue
            if c == '"':
                in_string = False
            i += 1
            continue

        if in_char:
            if c == "\\":
                i += 2
                continue
            if c == "'":
                in_char = False
            i += 1
            continue

        if c == "/" and i + 1 < n and src[i + 1] == "/":
            in_line_comment = True
            lc_start = i
            i += 2
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "*":
            in_block = True
            block_depth = 1
            bc_start = i
            i += 2
            continue
        if c == '"':
            in_string = True
            i += 1
            continue
        if c == "r" and i + 1 < n and src[i + 1] == '"':
            in_string = True
            i += 2
            continue
        if c == "r" and i + 1 < n and src[i + 1] == "#":
            j = i + 1
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                str_depth = j - (i + 1)
                hash_run = 0
                i = j + 1
                continue
        if c == "'":
            # rustc-style lookahead: `'\..'`, `'x'` (any single char, incl.
            # '"'), or an ident run immediately followed by a tick is a char
            # literal; `'ident` followed by anything else is a lifetime
            # (e.g. &'static str, <'a>).
            if i + 1 < n and src[i + 1] == "\\":
                in_char = True
                i += 1
                continue
            if i + 2 < n and src[i + 1] != "'" and src[i + 2] == "'":
                in_char = True  # 'x' single-char literal (covers '"')
            else:
                j = i + 1
                while j < n and is_ident_char(src[j]):
                    j += 1
                if j > i + 1 and j < n and src[j] == "'":
                    in_char = True  # 'x' char literal
            # else lifetime tick — just skip the tick
            i += 1
            continue
        i += 1

    return spans


def line_of_offset(src: str, off: int) -> int:
    return src.count("\n", 0, off) + 1
