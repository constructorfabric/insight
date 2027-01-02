"""Browser wiring for the UI journeys.

The browser's base URL is not set here. `tests/stand/conftest.py` resolves the
stand once into pytest-base-url's `base_url` option, and pytest-playwright
already reads that fixture to configure every context — so `page.goto("/")`
lands on the stand, and a journey that needs the address asks for `base_url`
and gets the one the browser was actually given.

That URL has to name a **trustworthy** origin, and not for convenience.
`__Host-` prefixed cookies are stored from nowhere else: any `https://` stand
qualifies, and over plain http a browser trusts exactly one host name.
Point a runner at `gateway:8080` and the session cookie is dropped without a
word: the SPA sees `/auth/me` 401, restarts the login, and loops until the
gateway's rate limiter turns it into a 503 that looks like a broken backend.
Chromium's `--unsafely-treat-insecure-origin-as-secure` does not help —
`window.isSecureContext` was measured as `false` with the flag on Chromium 149,
in `launch()` and `launch_persistent_context()`, with and without
`--user-data-dir`.

So a plain-http compose stand is addressed as `localhost:<port>`, which is
genuinely trustworthy and needs no flags: a containerised runner joins the
gateway's network namespace (`--network container:insight-gateway`), a
host-side run uses the published port. A deployed stand is reached at its own
https origin. Every one of them matches the stand's registered
`/auth/callback` redirect URI, so one configuration serves them all.
"""

from __future__ import annotations

import copy
import json
import os
import time
from collections.abc import Callable, Iterator
from contextlib import ExitStack
from datetime import UTC, datetime
from urllib.parse import urlencode

import pytest
from _pytest.terminal import TerminalReporter
from api.analytics import query_window
from insight_stand import (
    ADMIN_ROLE,
    LEAD_ROLE,
    Manifest,
    Person,
    TokenOwnerError,
    check_token_owner,
    login_token,
    persona_password,
    verify_realm_roles,
)
from insight_stand.session import DEFAULT_MAX_SESSION_AGE_S
from playwright.sync_api import Browser, BrowserContext, Page, StorageState, expect
from pytest_playwright.pytest_playwright import CreateContextCallback

from .page_watch import USAGE_PATH, PageWatch
from .pages.keycloak_login_page import KeycloakLoginPage
from .pages.login_page import LoginPage
from .pages.portal_shell import PortalShell
from .portal import PortalPage
from .steps import step

# Playwright's own defaults are already generous where it matters — 30s for
# actions and navigation — so they are left alone. `expect()` is the exception:
# its 5s default is tight for a cold SPA that renders after an OIDC round trip,
# and raising it is what lets the journeys use web-first assertions instead of
# sleeping or retrying.
expect.set_options(timeout=15_000)
_NAVIGATION_EXTRAS = pytest.StashKey[list[str]]()


def pytest_terminal_summary(terminalreporter: TerminalReporter) -> None:
    extras = terminalreporter.config.stash.get(_NAVIGATION_EXTRAS, None)
    if extras is None:
        return
    terminalreporter.write_sep("-", "Navigation entries absent from the expected list")
    for entry in extras or ["None"]:
        terminalreporter.write_line(entry)


@pytest.fixture
def navigation_extras(pytestconfig: pytest.Config) -> list[str]:
    extras: list[str] = []
    pytestconfig.stash[_NAVIGATION_EXTRAS] = extras
    return extras


SHOW_PLANNED_KEY = "insight.portal.showPlanned"
SMOKE_WINDOW_DAYS = 30


def _show_planned_sections(context: BrowserContext, base_url: str) -> None:
    context.add_init_script(
        f"""if (window.location.origin === new URL({json.dumps(base_url)}).origin) {{
            window.localStorage.setItem({json.dumps(SHOW_PLANNED_KEY)}, "true");
        }}"""
    )


def _without_planned_sections(state: StorageState) -> StorageState:
    """The signed-in state, with "Show planned sections" back at its default, off.

    The sign-in context turns the setting on, so its saved local storage holds it.
    """
    kept = copy.deepcopy(state)
    for origin in kept.get("origins", []):
        origin["localStorage"] = [
            item for item in origin["localStorage"] if item["name"] != SHOW_PLANNED_KEY
        ]
    return kept


@pytest.fixture(scope="session")
def browser_state_for(
    browser: Browser, stand_manifest: Manifest, base_url: str
) -> Callable[[str], StorageState]:
    states: dict[str, tuple[float, StorageState]] = {}

    def state_for(name: str) -> StorageState:
        person = stand_manifest.fixture(name)
        verify_realm_roles(person)
        if name == "ceo" and not {ADMIN_ROLE, LEAD_ROLE}.issubset(person.realm_roles):
            raise pytest.UsageError("portal smoke requires a persona with admin and lead roles")

        cached = states.get(person.email)
        if cached and time.monotonic() - cached[0] < DEFAULT_MAX_SESSION_AGE_S:
            return cached[1]

        with step(f"Sign in to Insight as the {name} persona"):
            context = browser.new_context(base_url=base_url, service_workers="block")
            _show_planned_sections(context, base_url)
            context.route(f"**{USAGE_PATH}", lambda route: route.fulfill(status=204))
            try:
                page = context.new_page()
                _sign_in(page, base_url, person)
                with step("Verify the Insight portal opened"):
                    expect(PortalShell(page).rail.zones().first).to_be_visible(timeout=30_000)
                states[person.email] = (time.monotonic(), context.storage_state())
            finally:
                context.close()

        return states[person.email][1]

    return state_for


def _sign_in(page: Page, base_url: str, person: Person) -> None:
    login = LoginPage(page)
    token = login_token()
    if token:
        response = login.sign_in_with_token(token)
        assert response.status == 204, f"Token sign-in must set a session, got {response.status}"
        try:
            check_token_owner(login.session_person_id(), person)
        except TokenOwnerError as exc:
            pytest.skip(str(exc))
        page.goto(PortalShell.PATH, wait_until="domcontentloaded")
        return

    response = login.start()
    assert 300 <= response.status < 400, "Login must redirect to the IdP"
    location = response.headers.get("location")
    assert location, "Login redirect must name the authorize endpoint"
    login.open_password_form(location, base_url)
    KeycloakLoginPage(page).fill_and_submit(person.email, persona_password(person.email))


@pytest.fixture
def browser_page_for(
    browser_state_for: Callable[[str], StorageState],
    new_context: CreateContextCallback,
    base_url: str,
) -> Callable[[str], Page]:
    def page_for(name: str) -> Page:
        state = browser_state_for(name)
        context = new_context(storage_state=state, service_workers="block")
        _show_planned_sections(context, base_url)
        context.route(f"**{USAGE_PATH}", lambda route: route.fulfill(status=204))
        return context.new_page()

    return page_for


@pytest.fixture
def browser_page_with_planned_off_for(
    browser_state_for: Callable[[str], StorageState],
    new_context: CreateContextCallback,
) -> Callable[[str], Page]:
    """A signed-in page with "Show planned sections" at its default, off."""

    def page_for(name: str) -> Page:
        state = _without_planned_sections(browser_state_for(name))
        context = new_context(storage_state=state, service_workers="block")
        context.route(f"**{USAGE_PATH}", lambda route: route.fulfill(status=204))
        return context.new_page()

    return page_for


@pytest.fixture
def portal_smoke_for(
    browser_page_for: Callable[[str], Page], base_url: str, stand_manifest: Manifest
) -> Iterator[Callable[[str], PortalPage]]:
    path = PortalShell.PATH
    if stand_manifest.data_window:
        start, end = query_window(
            stand_manifest, max_days=SMOKE_WINDOW_DAYS - 1, end_by=datetime.now(UTC).date()
        )
        path = f"{PortalShell.PATH}?{urlencode({'from': start, 'to': end})}"
    with ExitStack() as observers:

        def portal_for(name: str) -> PortalPage:
            page = browser_page_for(name)
            watch = PageWatch(page.context, base_url)
            observers.enter_context(watch.observing(os.environ.get("INSIGHT_FORCE_500") or None))
            shell = PortalShell(page)
            shell.go(path)
            return PortalPage(shell, watch)

        yield portal_for


@pytest.fixture
def ceo_portal(portal_smoke_for: Callable[[str], PortalPage]) -> PortalPage:
    return portal_smoke_for("ceo")


@pytest.fixture
def admin_operator_portal(portal_smoke_for: Callable[[str], PortalPage]) -> PortalPage:
    return portal_smoke_for("admin_operator")
