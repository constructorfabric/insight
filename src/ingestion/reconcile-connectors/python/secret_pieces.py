"""Whether a text holds a piece of a secret value.

One rule for each message from outside that reconcile stores or logs: the text
holds a secret when the text, or a decoding of it, holds PIECE_CHARS characters
in a row of a secret value, or all of a shorter value.
"""

from __future__ import annotations

import base64
import binascii
import html
import re
import sys
import unicodedata
from collections.abc import Iterable, Iterator
from urllib.parse import unquote, unquote_plus

PIECE_CHARS = 8
# SAFETY: a shorter value is not looked for. It occurs by chance in any message, and
# 95**3 tries guess three printable characters.
MIN_SECRET_CHARS = 4
# INVARIANT: larger than the part of the text that a caller keeps, so that a piece
# that the cut of the kept part splits is still found.
EXAMINED_MAX_CHARS = 2000
FORMS_MAX_CHARS = 200_000
DECODE_ROUNDS = 3
ENCODED_TOKEN = re.compile(r"[A-Za-z0-9+/_-]{6,}")
HEX_RUN = re.compile(r"[0-9A-Fa-f]{8,}")
ESCAPE = re.compile(r"\\(?:u([0-9A-Fa-f]{4})|U([0-9A-Fa-f]{8})|x([0-9A-Fa-f]{2})|(.))", re.DOTALL)
ESCAPED_CHARS = {"n": "\n", "r": "\r", "t": "\t", "b": "\b", "f": "\f"}
URLSAFE_ALPHABET = str.maketrans("-_", "+/")


def _folds(text: str) -> set[str]:
    text = text.replace("\0", "")
    # SAFETY: both folds. NFKC alone joins a letter of a piece with a combining mark after it.
    return {" ".join(form.split()).casefold() for form in (text, unicodedata.normalize("NFKC", text))}


def _unescaped(text: str) -> str:
    def character(match: re.Match[str]) -> str:
        code = match.group(1) or match.group(2) or match.group(3)
        if code is None:
            return ESCAPED_CHARS.get(match.group(4), match.group(4))
        point = int(code, 16)
        return chr(point) if point <= sys.maxunicode else match.group(0)

    return ESCAPE.sub(character, text).encode("utf-16", "surrogatepass").decode("utf-16", "replace")


def _base64(piece: str) -> str:
    data = piece.translate(URLSAFE_ALPHABET)
    data = data[: len(data) - (len(data) % 4 == 1)]
    try:
        return base64.b64decode(data + "=" * (-len(data) % 4)).decode("utf-8", "replace")
    except binascii.Error:
        return ""


def _hex(run: str) -> str:
    return bytes.fromhex(run[: len(run) // 2 * 2]).decode("utf-8", "replace")


def _decoded_once(text: str) -> Iterator[str]:
    yield unquote(text)
    yield unquote_plus(text)
    yield html.unescape(text)
    yield _unescaped(text)
    for token in ENCODED_TOKEN.findall(text):
        yield from (_base64(token[offset:]) for offset in range(4))
    for run in HEX_RUN.findall(text):
        yield from (_hex(run[offset:]) for offset in range(2))


def _forms(text: str) -> set[str] | None:
    forms = pending = {text}
    for _ in range(DECODE_ROUNDS):
        decoded: set[str] = set()
        for form in pending:
            decoded.update(_decoded_once(form))
        pending = decoded - forms
        forms = forms | pending
        if sum(map(len, forms)) > FORMS_MAX_CHARS:
            return None
    return set().union(*map(_folds, forms))


def holds_a_secret(text: str, secrets: Iterable[str]) -> bool:
    forms = _forms(text[:EXAMINED_MAX_CHARS])
    if forms is None:
        return True
    pieces: set[str] = set()
    for form in forms:
        pieces.update(form[start : start + PIECE_CHARS] for start in range(len(form) - PIECE_CHARS + 1))
    for secret in set().union(*map(_folds, secrets)):
        if len(secret) < MIN_SECRET_CHARS:
            continue
        if len(secret) < PIECE_CHARS:
            if any(secret in form for form in forms):
                return True
        elif any(secret[start : start + PIECE_CHARS] in pieces for start in range(len(secret) - PIECE_CHARS + 1)):
            return True
    return False
