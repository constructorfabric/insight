from __future__ import annotations

import base64

import pytest
import secret_pieces
from secret_pieces import holds_a_secret

SECRET = "SuperSecretToken1"


def b64(text: str) -> str:
    return base64.b64encode(text.encode()).decode()


@pytest.mark.parametrize(
    ("message", "secrets", "holds"),
    [
        ("refused SuperSec", [SECRET], True),
        ("refused cretToke", [SECRET], True),
        ("refused SuperSe", [SECRET], False),
        ("refused SUPERSECRET", [SECRET], True),
        (f"refused {b64('cretToke')}", [SECRET], True),
        ("refused cret%54oke", [SECRET], True),
        ("refused 6372657454 6f6b65", [SECRET], False),
        ("refused hunter2", ["hunter2"], True),
        ("refused hunter", ["hunter2"], False),
        ("pin 123 refused", ["123"], False),
        ("refused SuperSec", [], False),
        ("x" * 990 + " SuperSecretToken1", [SECRET], True),
        ("x" * secret_pieces.EXAMINED_MAX_CHARS + SECRET, [SECRET], False),
    ],
    ids=[
        "first-piece",
        "middle-piece",
        "seven-characters",
        "other-case",
        "base64-of-a-piece",
        "percent-encoded-piece",
        "hex-split-in-two",
        "short-value-whole",
        "short-value-part",
        "under-the-minimum",
        "no-secrets",
        "across-the-stored-cut",
        "past-what-is-examined",
    ],
)
def test_a_text_holds_a_secret_when_it_holds_any_eight_characters_of_one(
    message: str, secrets: list[str], holds: bool
) -> None:
    assert holds_a_secret(message, secrets) is holds, f"should be {holds}: {message[-40:]!r}"


def _pinned_cases() -> list[tuple[str, str, list[str], bool]]:
    cases = [
        (f"base64-at-byte-{byte}-char-{char}", "refused " + "x" * char + b64("u" * byte + SECRET), [SECRET], True)
        for byte in range(3)
        for char in range(4)
    ]
    cases += [
        ("base64-after-a-slash", f"GET /hooks/x/{b64(SECRET)}", [SECRET], True),
        ("base64-after-a-hyphen", f"header x-auth-{b64(SECRET)}-end", [SECRET], True),
        ("hex-at-an-even-offset", f"refused {SECRET.encode().hex()}", [SECRET], True),
        ("hex-at-an-odd-offset", f"refused a{SECRET.encode().hex()}", [SECRET], True),
        ("third-decode-round", f"refused {b64(b64(SECRET)).encode().hex()}", [SECRET], True),
        ("urlsafe-alphabet", "refused " + URLSAFE.rstrip("="), ["??>>??>>??>>??>>"], True),
        ("four-characters-whole", "refused k3y9", ["k3y9"], True),
        ("three-characters", "refused k3y", ["k3y"], False),
        ("whitespace-folded", "refused correct\n\thorse\n\tbattery", ["correct horse battery"], True),
        ("compatibility-form-in-the-text", "refused \uff33\uff55\uff50\uff45\uff52\uff33\uff45\uff43", [SECRET], True),
        ("compatibility-form-in-the-secret", "refused k2y-9", ["k\u00b2y-9"], True),
        ("nul-between-pieces", "refused Supe\0rSecre\0tToken1", [SECRET], True),
        ("combining-mark-after-the-piece", "refused abcdefge\u0301", ["QQabcdefgeRR"], True),
    ]
    return cases


URLSAFE = base64.urlsafe_b64encode(b"??>>??>>??>>??>>").decode()
PINNED = _pinned_cases()


@pytest.mark.parametrize(
    ("message", "secrets", "holds"), [case[1:] for case in PINNED], ids=[case[0] for case in PINNED]
)
def test_each_decoding_and_folding_finds_the_piece_that_only_it_shows(
    message: str, secrets: list[str], holds: bool
) -> None:
    assert holds_a_secret(message, secrets) is holds, f"should be {holds}: {message!r}"


def test_a_text_too_costly_to_decode_counts_as_holding_a_secret(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(secret_pieces, "FORMS_MAX_CHARS", 100)

    assert holds_a_secret(f"refused {b64('x' * 200)}", [SECRET])
