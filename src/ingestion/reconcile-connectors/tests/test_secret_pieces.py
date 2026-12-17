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


def test_a_text_too_costly_to_decode_counts_as_holding_a_secret(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(secret_pieces, "FORMS_MAX_CHARS", 100)

    assert holds_a_secret(f"refused {b64('x' * 200)}", [SECRET])
