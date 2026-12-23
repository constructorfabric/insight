from collections.abc import Iterator
from datetime import datetime, timedelta
from itertools import batched

from source_sonarqube.api import Object, Params, ReadError, Unavailable, key
from source_sonarqube.cursors import OVERLAP, Cursor, DetailRetry, digest, finding_time
from source_sonarqube.records import Record, Scope


class FindingDetails:
    def __init__(self, scope: Scope, old: Cursor) -> None:
        self.scope = scope
        self.old = old
        self.pending = old.pending_details.copy()
        self.recent: dict[str, str] = {}
        self.seen: set[str] = set()

    def deliver(self, group: str, item: Object, *, retry: bool = False) -> Iterator[Record]:
        identifier = key(item)
        identity = group + ":" + identifier
        if identity in self.seen or (identity in self.pending and not retry):
            return
        self.seen.add(identity)
        fingerprint = digest(item)
        started = self.scope.client.server_date
        if retry or self.old.recent.get(identity) != fingerprint:
            try:
                yield from finding_details(self.scope, group, item)
            except Unavailable as exc:
                yield self.scope.unavailable(exc, identifier)
                self.defer(identity, started)
                return
        self.pending.pop(identity, None)
        if started and finding_time(item) >= started - OVERLAP:
            self.recent[identity] = fingerprint

    def defer(self, identity: str, started: datetime | None) -> None:
        previous = self.pending.get(identity)
        count = previous.count + 1 if previous and not previous.retry_at else 1
        retry_at = started + timedelta(hours=4) if started and count >= 3 else None
        self.pending[identity] = DetailRetry(count=count, retry_at=retry_at)

    def retry(self, started: datetime) -> Iterator[Record]:
        for group in ("issues", "hotspots"):
            keys = []
            for identity, failure in self.old.pending_details.items():
                if failure.retry_at and started < failure.retry_at:
                    continue
                if identity.startswith(group + ":"):
                    keys.append(identity.split(":", 1)[1])
            for batch in batched(keys, 50):
                yield from self.retry_batch(group, batch, started)

    def retry_batch(self, group: str, batch: tuple[str, ...], started: datetime) -> Iterator[Record]:
        params: Params = {**self.scope.params, group: ",".join(batch)}
        if group == "issues":
            params.update(components=self.scope.project, additionalFields="_all")
        else:
            params["project"] = self.scope.project
        missing = set(batch)
        try:
            for item in self.scope.client.items(group + "/search", group, **params):
                identifier = key(item)
                if identifier not in missing:
                    raise ReadError(f"Unexpected {group} detail key")
                missing.remove(identifier)
                yield from self.deliver(group, item, retry=True)
        except Unavailable as exc:
            yield self.scope.unavailable(exc, group)
        for identifier in missing:
            self.defer(group + ":" + identifier, started)


def finding_details(scope: Scope, group: str, item: Object) -> Iterator[Record]:
    identifier = key(item)
    if group == "issues":
        yield scope.record("issue", item, identifier)
        changes = scope.client.get("issues/changelog", issue=identifier)
        yield scope.record("issue_history", {"issue": identifier, "changes": changes}, identifier)
    else:
        yield scope.record("hotspot", item, identifier)
        yield scope.record("hotspot_review", scope.client.get("hotspots/show", hotspot=identifier), identifier)
