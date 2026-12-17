"""Keycloak's sign-in form."""

from __future__ import annotations

from playwright.sync_api import Locator, Page


class KeycloakLoginPage:
    def __init__(self, page: Page) -> None:
        self.page = page

    def username_field(self) -> Locator:
        return self.page.get_by_role("textbox").and_(self.page.locator('input[name="username"]'))

    def password_field(self) -> Locator:
        return self.page.get_by_role("textbox", name="Password")

    def submit_button(self) -> Locator:
        return self.page.get_by_role("button", name="Sign In")

    def fill_and_submit(self, username: str, password: str) -> None:
        self.username_field().fill(username)
        self.password_field().fill(password)
        self.submit_button().click()
