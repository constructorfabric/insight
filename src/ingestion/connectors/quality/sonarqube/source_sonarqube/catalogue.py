from collections.abc import Generator, Iterator
from datetime import datetime

from pydantic import TypeAdapter

from source_sonarqube.api import OBJECT, PAGE, Client, Object, ReadError, Unavailable, key, parse, rows
from source_sonarqube.cursors import digest, since
from source_sonarqube.records import Record, Scope

SEARCH_LIMIT = 10_000
RULE_FIELDS = (
    "actives,cleanCodeAttribute,createdAt,debtRemFn,defaultDebtRemFn,defaultRemFn,deprecatedKeys,"
    "descriptionSections,educationPrinciples,gapDescription,htmlDesc,htmlNote,internalKey,isExternal,"
    "isTemplate,lang,langName,mdDesc,mdNote,name,noteLogin,params,remFn,remFnOverloaded,repo,scope,"
    "severity,status,sysTags,tags,templateKey,updatedAt"
)


def metric_catalog(client: Client) -> list[Object]:
    return list(client.items("metrics/search", "metrics"))


def catalogue(client: Client, previous: datetime | None = None) -> Generator[Record, None, bool]:
    complete = True
    root = Scope(client)
    for metric in metric_catalog(client):
        yield root.record("metric", metric, key(metric))
    for profile in rows(client.get("qualityprofiles/search"), "profiles"):
        pid = key(profile)
        yield root.record("profile", profile, pid)
        try:
            yield from profile_details(root, profile, previous)
        except Unavailable as exc:
            complete = False
            yield root.unavailable(exc, pid)
    for page in rule_pages(client, f=RULE_FIELDS):
        for rule in rows(page, "rules"):
            yield root.record("rule", {"catalog": rule, "detail": {"rule": rule, "actives": []}}, key(rule))
    return complete


def profile_details(root: Scope, profile: Object, previous: datetime | None) -> Iterator[Record]:
    pid = key(profile)
    for page in rule_pages(root.client, qprofile=pid, activation="true", f="actives"):
        active = parse(OBJECT, page.get("actives", {}))
        for rule in rows(page, "rules"):
            rid = key(rule)
            yield root.record("active_rule", {"profile": pid, "rule": rid, "settings": rows(active, rid)}, pid, rid)
    for event in root.client.items(
        "qualityprofiles/changelog",
        "events",
        qualityProfile=key(profile, "name"),
        language=key(profile, "language"),
        **since(previous, "since"),
    ):
        yield root.record("profile_change", {"profile": pid, "event": event}, pid, digest(event))


def rule_pages(client: Client, **filters: str) -> Iterator[Object]:
    facet = next((name for name in ("repositories", "severities", "statuses", "types") if name not in filters), None)
    params = {"facets": facet} if facet else {}
    seen = set()
    for data in client.pages("rules/search", **params, **filters):
        page = parse(PAGE, data)
        total = page.paging.total if page.paging else page.total
        if total is None:
            raise ReadError("Missing rule total")
        if total > SEARCH_LIMIT:
            if not facet:
                raise ReadError("SonarQube rule partition exceeds 10,000 results")
            buckets = next((rows(f, "values") for f in rows(data, "facets") if key(f, "property") == facet), [])
            sizes = {key(b, "val"): parse(TypeAdapter(int), b.get("count")) for b in buckets}
            values = [name for name, count in sizes.items() if count]
            if facet == "repositories" and sum(sizes.values()) < total:
                values = [key(repo) for repo in rows(client.get("rules/repositories"), "repositories")]
            for value in values:
                for part in rule_pages(client, **filters, **{facet: value}):
                    seen.update(key(rule) for rule in rows(part, "rules"))
                    yield part
            break
        seen.update(key(rule) for rule in rows(data, "rules"))
        yield data
    if len(seen) != total:
        raise ReadError("Incomplete results for rules/search")
