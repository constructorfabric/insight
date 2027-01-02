"""A custom dashboard at `/dashboards/<id>`, drawn by FrontX.

FrontX draws each widget as a cell: a `group` named after the widget, with a
menu button named `More for <widget>` and a `Details` button for each person
who sees it.
"""

from __future__ import annotations

import re

from playwright.sync_api import Locator, Page

from ..steps import step

# INVARIANT: these are the cannot-be-shown texts that frontx-board.tsx gives FrontX, one per failure kind.
CELL_FAILURE = re.compile(
    r"^(This widget couldn't be loaded\.|The metric could not be run\.|Couldn't draw this widget\.)$"
)


class CustomDashboardPage:
    def __init__(self, page: Page) -> None:
        self.page = page

    def go(self, path: str) -> None:
        with step(f"Open the dashboard at {path}"):
            self.page.goto(path)

    def card_menu(self, widget: str) -> Locator:
        return self.page.get_by_role("button", name=f"More for {widget}", exact=True)

    def cell(self, widget: str) -> Locator:
        return self.page.get_by_role("group", name=widget, exact=True)

    def details(self, widget: str) -> Locator:
        return self.cell(widget).get_by_role("button", name="Details", exact=True)

    def cell_failure(self, widget: str) -> Locator:
        return self.cell(widget).get_by_text(CELL_FAILURE)

    def drilldown(self, widget: str) -> Locator:
        return self.page.get_by_role("dialog", name=widget)

    def drilldown_rows(self, widget: str) -> Locator:
        return self.drilldown(widget).get_by_role("table").get_by_role("row")
