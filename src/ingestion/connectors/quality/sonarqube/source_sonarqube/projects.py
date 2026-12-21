import json
import logging
from collections.abc import Generator, Iterator
from dataclasses import replace
from datetime import datetime, timedelta
from itertools import batched
from typing import TypedDict

from pydantic import TypeAdapter

from source_sonarqube.activity import project_details
from source_sonarqube.api import (
    KEY,
    OBJECT,
    PAGE,
    Client,
    Object,
    PageShift,
    Params,
    ReadError,
    Unauthorized,
    Unavailable,
    key,
    parse,
    rows,
)
from source_sonarqube.catalogue import metric_catalog
from source_sonarqube.cursors import (
    OVERLAP,
    Boundary,
    Cursor,
    Failure,
    Project,
    Projects,
    digest,
    finding_time,
    since,
    timestamp,
)
from source_sonarqube.records import Record, Scope

SEARCH_LIMIT = 10_000
LOGGER = logging.getLogger(__name__)


def project_list(client: Client) -> list[Object]:
    return list(client.components("components/search", qualifiers="TRK"))


def branches(project: Scope) -> list[Object]:
    return rows(project.client.get("project_branches/list", project=project.project), "branches")


class Job(TypedDict):
    project: str
    group: str
    data: Object
    last: bool


def project_jobs(scope: Scope, item: Object, paused: set[str]) -> list[Job]:
    jobs = [Job(project=scope.project, group="project", data=item, last=False)]
    for group, path, field in (
        ("branch", "project_branches/list", "branches"),
        ("pull", "project_pull_requests/list", "pullRequests"),
    ):
        if field in paused:
            continue
        try:
            values = rows(scope.client.get(path, project=scope.project), field)
        except Unauthorized:
            raise
        except Unavailable as exc:
            jobs.append(
                Job(project=scope.project, group="access", data={"path": path, "status": exc.status}, last=False)
            )
            values = []
        except ReadError as exc:
            jobs.append(
                Job(project=scope.project, group="error", data={"reason": str(exc), "listing": field}, last=False)
            )
            continue
        if group == "branch" and not values:
            values = [{}]
        jobs.extend(Job(project=scope.project, group=group, data=value, last=False) for value in values)
    jobs[-1]["last"] = True
    return jobs


class ProjectReader:
    def __init__(self, client: Client, state: Projects) -> None:
        self.client = client
        self.state = state
        self.active: dict[str, set[str]] = {}
        self.retain: set[str] = set()

    def jobs(self) -> Iterator[Job]:
        self.client.server_date = None
        self.metrics = [key(m) for m in metric_catalog(self.client)]
        fallback = self.client.server_date
        self.client.server_date = None
        items = project_list(self.client)
        self.now = self.client.server_date or fallback
        for stale in self.state.keys() - {key(i) for i in items}:
            del self.state[stale]

        for item in items:
            pid = key(item)
            previous = self.state.get(pid, Project())
            paused = set()
            for name, failure in previous.failures.items():
                if self.now and failure.retry_at and self.now < failure.retry_at:
                    fields = {"project": pid, "scope": name, "reason": failure.reason}
                    LOGGER.warning(json.dumps({"message": "The source skipped a scope.", **fields}), extra=fields)
                    paused.add(name)

            if paused.intersection({"branches", "pullRequests"}):
                self.retain.add(pid)
            self.active[pid] = {"project", *paused}
            jobs = project_jobs(Scope(self.client, pid), item, paused)
            unavailable = {key(job["data"], "listing") for job in jobs if job["group"] == "error"}
            recovered = {"branches", "pullRequests"} - unavailable - paused
            if recovered.intersection(previous.failures):
                failures = {k: v for k, v in previous.failures.items() if k not in recovered}
                self.state[pid] = previous.model_copy(update={"failures": failures})
            yield from jobs

    def read(self, job: Job) -> Iterator[Record]:
        pid = job["project"]
        previous = self.state.get(pid, Project())
        scope = Scope(self.client, pid)
        name = job["group"]
        failures = previous.failures.copy()
        updated = previous
        try:
            if name == "branch":
                if job["data"]:
                    scope = replace(scope, branch=key(job["data"], "name"))
                name = "branch:" + scope.branch
            elif name == "pull":
                scope = replace(scope, pull_request=key(job["data"]))
                name = "pull:" + scope.pull_request
            elif name == "error":
                self.retain.add(pid)
                name = key(job["data"], "listing")
            self.active[pid].add(name)
            failure = failures.get(name)
            if not (failure and failure.retry_at and self.now and self.now < failure.retry_at):
                if failure and failure.retry_at:
                    del failures[name]
                updated = yield from self.process(scope, job, previous)
                failures.pop(name, None)
        except Unauthorized:
            raise
        except ReadError as exc:
            count = min(3, failures[name].count + 1) if name in failures else 1
            yield scope.incomplete(str(exc), attempt=f"{job['group']}-{count}")
            retry_at = self.now + timedelta(hours=4) if self.now and count >= 3 else None
            failures[name] = Failure(count=count, reason=str(exc), retry_at=retry_at)

        if job["last"] and pid not in self.retain:
            scopes = {k: v for k, v in updated.scopes.items() if k in self.active[pid]}
            failures = {k: v for k, v in failures.items() if k in self.active[pid]}
            updated = updated.model_copy(update={"scopes": scopes})
        self.state[pid] = updated.model_copy(update={"failures": failures})

    def process(self, scope: Scope, job: Job, previous: Project) -> Generator[Record, None, Project]:
        group = job["group"]
        data = job["data"]
        if group == "project":
            yield scope.record("project", data)
            return (yield from project_details(scope, previous, SEARCH_LIMIT))
        if group == "error":
            raise ReadError(key(data, "reason"))
        if group == "access":
            self.retain.add(scope.project)
            yield scope.unavailable(Unavailable(key(data, "path"), parse(TypeAdapter(int), data["status"])))
            return previous

        if group == "branch":
            if data:
                yield scope.record("branch", data)
            name = "branch:" + scope.branch
            cursor = yield from branch_data(scope, self.metrics, previous.scopes.get(name, Cursor()), previous.queue)
        else:
            yield scope.record("pull_request", data)
            name = "pull:" + scope.pull_request
            old = previous.scopes.get(name, Cursor())
            inventory = digest(data)
            if inventory != old.inventory:
                yield from current_inventory(scope, self.metrics)
            date = timestamp(key(data, "analysisDate")) if data.get("analysisDate") else None
            earliest = date if date != old.pull_date else None
            cursor = yield from findings(scope, old, inventory=inventory, earliest=earliest, pull_date=date)
        return previous.model_copy(update={"scopes": previous.scopes | {name: cursor}})


def projects(client: Client) -> Iterator[Record]:
    reader = ProjectReader(client, {})
    for job in reader.jobs():
        yield from reader.read(job)


def analysis_scope(scope: Scope, analysis: Object) -> Scope:
    return replace(
        scope, analysis=key(analysis), revision=parse(KEY, analysis["revision"]) if analysis.get("revision") else ""
    )


def branch_data(scope: Scope, metrics: list[str], old: Cursor, queue: str) -> Generator[Record, None, Cursor]:
    analyses = old.analyses
    earliest = None
    try:
        for analysis in scope.client.items(
            "project_analyses/search", "analyses", project=scope.project, **scope.params, **since(old.analyses.date)
        ):
            date = timestamp(key(analysis, "date"))
            result = analysis_scope(scope, analysis)
            if old.analyses.contains(date, result.analysis):
                continue
            earliest = min(earliest, date) if earliest else date
            yield result.record("analysis", analysis)
            try:
                status = scope.client.get("qualitygates/project_status", analysisId=result.analysis)
                yield result.record("gate_result", status)
            except Unavailable as exc:
                yield result.unavailable(exc, result.analysis)
            analyses = analyses.advance(date, result.analysis)
    except Unavailable as exc:
        yield scope.unavailable(exc)
        analyses = old.analyses

    inventory = ""
    if not analyses.date:
        inventory = queue or "unavailable"
        if inventory != old.inventory:
            yield from current_inventory(scope, metrics)

    history = old.history
    if analyses.date and (not history or analyses.date > history):
        history = yield from metric_history(scope, metrics, history, analyses.date)
    return (yield from findings(scope, old, earliest=earliest, analyses=analyses, history=history, inventory=inventory))


def metric_history(
    scope: Scope, metrics: list[str], previous: datetime | None, newest: datetime
) -> Generator[Record, None, datetime | None]:
    try:
        for batch in batched(metrics, 15):
            for page in scope.client.pages(
                "measures/search_history",
                component=scope.project,
                metrics=",".join(batch),
                **scope.params,
                **since(previous),
                **since(newest, "to"),
            ):
                for series in rows(page, "measures"):
                    metric = key(series, "metric")
                    for point in rows(series, "history"):
                        date = key(point, "date")
                        instant = timestamp(date)
                        if instant > newest or previous and instant <= previous:
                            continue
                        yield scope.record("metric_history", {"metric": metric, "point": point}, metric, date)
    except Unavailable as exc:
        yield scope.unavailable(exc)
        return previous
    return newest


def search(scope: Scope, group: str, floor: datetime | None = None, **filters: str) -> Iterator[Object]:
    initial = group == "issues" and floor is None
    delivered = set()
    for attempt in range(3):
        try:
            for item in search_pages(scope, group, floor, filters):
                identifier = key(item)
                if identifier not in delivered:
                    delivered.add(identifier)
                    yield item
            return
        except PageShift:
            if not initial or attempt == 2:
                raise


def search_pages(scope: Scope, group: str, floor: datetime | None, filters: dict[str, str]) -> Iterator[Object]:
    path = group + "/search"
    params: Params = {"project": scope.project, **scope.params}
    if group == "issues":
        params = {
            "components": scope.project,
            "additionalFields": "_all",
            "s": "UPDATE_DATE",
            "asc": "true" if floor is None else "false",
            **scope.params,
        }
    seen: set[str] = set()
    for data in scope.client.pages(path, **params, **filters):
        page = parse(PAGE, data)
        total = page.paging.total if page.paging else page.total
        if total is None:
            raise ReadError("Missing search total")
        if total > SEARCH_LIMIT and (group != "issues" or not floor):
            yield from large_search(scope, group, total, params, filters)
            return
        for item in rows(data, group):
            if floor and group == "issues" and finding_time(item) < floor:
                return
            seen.add(key(item))
            yield item
        if len(seen) >= SEARCH_LIMIT and total > SEARCH_LIMIT:
            yield from large_search(scope, group, total, params, filters)
            return
    if len(seen) != total:
        raise PageShift(f"Incomplete results for {path}")


def large_search(scope: Scope, group: str, total: int, params: Params, filters: dict[str, str]) -> Iterator[Object]:
    seen: set[str] = set()
    for index in range(1, (total + 99) // 100 + 1):
        page = scope.client.get(group + "/list", project=scope.project, **scope.params, **filters, p=index, ps=100)
        keys = [key(item) for item in rows(page, group)]
        if not keys or len(set(keys)) != len(keys) or seen.intersection(keys):
            raise PageShift(f"Unstable {group} index")
        seen.update(keys)
        for batch in batched(keys, 50):
            selected = scope.client.items(group + "/search", group, **params, **{group: ",".join(batch)})
            details = list(selected)
            if {key(item) for item in details} != set(batch):
                raise ReadError(f"Incomplete {group} details")
            yield from details
    if len(seen) != total:
        raise PageShift(f"Incomplete {group} index")


def findings(
    scope: Scope,
    old: Cursor,
    *,
    inventory: str,
    earliest: datetime | None = None,
    pull_date: datetime | None = None,
    analyses: Boundary | None = None,
    history: datetime | None = None,
) -> Generator[Record, None, Cursor]:
    client = scope.client
    client.server_date = None
    floor = old.floor
    for date in (old.pending_floor, earliest):
        if date and floor:
            floor = min(floor, date)
    recent = {}
    seen = set()
    available = True
    for group, field, values in (
        ("issues", "resolved", ("false", "true")),
        ("hotspots", "status", ("TO_REVIEW", "REVIEWED")),
    ):
        for value in values:
            try:
                for item in search(scope, group, floor, **{field: value}):
                    updated = finding_time(item)
                    if floor and updated < floor:
                        continue
                    identity = group + ":" + key(item)
                    fingerprint = digest(item)
                    if client.server_date and updated >= client.server_date - OVERLAP:
                        recent[identity] = fingerprint
                    if identity in seen or old.recent.get(identity) == fingerprint:
                        continue
                    seen.add(identity)
                    yield from finding_details(scope, group, item)
            except Unavailable as exc:
                available = False
                yield scope.unavailable(exc, value)
    if available and not client.server_date:
        raise ReadError("Missing SonarQube server date")
    return Cursor(
        started=client.server_date if available else old.started,
        recent=recent if available else old.recent,
        inventory=inventory,
        pull_date=pull_date,
        pending_floor=floor if not available and floor != old.floor else None,
        analyses=analyses or old.analyses,
        history=history,
    )


def finding_details(scope: Scope, group: str, item: Object) -> Iterator[Record]:
    identifier = key(item)
    try:
        if group == "issues":
            yield scope.record("issue", item, identifier)
            changes = scope.client.get("issues/changelog", issue=identifier)
            yield scope.record("issue_history", {"issue": identifier, "changes": changes}, identifier)
        else:
            yield scope.record("hotspot", item, identifier)
            yield scope.record("hotspot_review", scope.client.get("hotspots/show", hotspot=identifier), identifier)
    except Unavailable as exc:
        yield scope.unavailable(exc, identifier)


def current_inventory(scope: Scope, metrics: list[str]) -> Iterator[Record]:
    try:
        yield from current_measures(scope, metrics)
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        for component in scope.client.components(
            "components/tree", component=scope.project, strategy="all", **scope.params
        ):
            file = key(component)
            yield scope.record("component", component, file=file)
            if key(component, "qualifier") in {"FIL", "UTS"}:
                try:
                    yield from current_measures(scope, metrics, file)
                except Unavailable as exc:
                    yield scope.unavailable(exc, file)
    except Unavailable as exc:
        yield scope.unavailable(exc)


def current_measures(scope: Scope, metrics: list[str], file: str = "") -> Iterator[Record]:
    for measure in component_measures(scope, metrics, file):
        yield scope.record("measure", measure, key(measure, "metric"), file=file)


def component_measures(scope: Scope, metrics: list[str], file: str) -> Iterator[Object]:
    for batch in batched(metrics, 15):
        data = scope.client.get(
            "measures/component", component=file or scope.project, metricKeys=",".join(batch), **scope.params
        )
        component = parse(OBJECT, data.get("component"))
        yield from rows(component, "measures")
