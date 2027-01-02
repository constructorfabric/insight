"""A cookie-keeping HTTP client that walks a Keycloak broker login.

Each tenant realm advertises `https://<tenant host>/kc`. The client sends
requests for those hosts, and for the other hosts of a login, to local ports,
so a login runs with the URLs the realm really emits. It keeps cookies by
path, and it sends `Secure` cookies over the local plain HTTP hop.
"""

import html
import re
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from http.cookies import SimpleCookie

FORM = re.compile(r'<form[^>]*id="kc-form-login"[^>]*action="([^"]+)"', re.DOTALL)
SOCIAL = re.compile(r'<a[^>]*id="social-([a-z0-9-]+)"[^>]*href="([^"]+)"', re.DOTALL)
MAX_HOPS = 20


class BrokerLoginError(Exception):
    pass


@dataclass(frozen=True)
class Page:
    url: str
    body: str

    def social_links(self) -> dict[str, str]:
        return {alias: urllib.parse.urljoin(self.url, html.unescape(href)) for alias, href in SOCIAL.findall(self.body)}

    def login_form_action(self) -> str | None:
        found = FORM.search(self.body)
        return urllib.parse.urljoin(self.url, html.unescape(found.group(1))) if found else None


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs) -> None:
        return None


class Browser:
    def __init__(self, routes: dict[str, str]) -> None:
        self.routes = {host: urllib.parse.urlsplit(base) for host, base in routes.items()}
        self.cookies: dict[tuple[str, str], str] = {}
        self.opener = urllib.request.build_opener(_NoRedirect)

    def _route(self, url: str) -> str:
        parts = urllib.parse.urlsplit(url)
        local = self.routes.get(parts.netloc)
        if local is not None:
            parts = parts._replace(scheme=local.scheme, netloc=local.netloc)
        return urllib.parse.urlunsplit(parts)

    def _cookie_header(self, path: str) -> str:
        return "; ".join(f"{name}={value}" for (prefix, name), value in self.cookies.items() if path.startswith(prefix))

    def _keep_cookies(self, headers) -> None:
        for raw in headers.get_all("Set-Cookie") or []:
            for name, morsel in SimpleCookie(raw).items():
                key = (morsel["path"] or "/", name)
                if morsel["max-age"] == "0" or not morsel.value:
                    self.cookies.pop(key, None)
                else:
                    self.cookies[key] = morsel.value

    def _send(self, url: str, form: dict[str, str] | None) -> tuple[int, str, str]:
        routed = self._route(url)
        request = urllib.request.Request(
            routed,
            data=urllib.parse.urlencode(form).encode() if form is not None else None,
            headers={"Cookie": self._cookie_header(urllib.parse.urlsplit(routed).path)},
        )
        try:
            # The guard only reaches its throwaway containers on 127.0.0.1.
            # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
            with self.opener.open(request, timeout=30) as resp:
                self._keep_cookies(resp.headers)
                return resp.status, "", resp.read().decode()
        except urllib.error.HTTPError as e:
            self._keep_cookies(e.headers)
            location = urllib.parse.urljoin(url, e.headers.get("Location") or "")
            return e.code, location, e.read().decode(errors="replace")

    def walk(self, url: str, stop_at: str, form: dict[str, str] | None = None) -> Page | str:
        """Follow redirects. Return the first URL under `stop_at`, else the page that ends the chain."""
        for _ in range(MAX_HOPS):
            status, location, body = self._send(url, form)
            form = None
            if status not in (301, 302, 303, 307):
                if status != 200:
                    raise BrokerLoginError(f"HTTP {status} at {url}: {body[:300]}")
                return Page(url, body)
            if location.startswith(stop_at):
                return location
            url = location
        raise BrokerLoginError(f"more than {MAX_HOPS} redirects from {url}")
