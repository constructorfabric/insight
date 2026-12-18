from collections.abc import Generator, Iterator
from dataclasses import replace
from datetime import datetime
from itertools import batched

from source_sonarqube.api import (
    KEY,
    OBJECT,
    PAGE,
    Client,
    Object,
    Params,
    ReadError,
    Unauthorized,
    Unavailable,
    key,
    parse,
    rows,
)
from source_sonarqube.cursors import (
    OVERLAP,
    Boundary,
    Cursor,
    Project,
    Projects,
    digest,
    finding_time,
    since,
    timestamp,
)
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


def catalogue(client: Client, previous: datetime | None = None) -> Iterator[Record]:
    root = Scope(client)
    for metric in metric_catalog(client):
        yield root.record("metric", metric, key(metric))
    for profile in rows(client.get("qualityprofiles/search"), "profiles"):
        pid = key(profile)
        yield root.record("profile", profile, pid)
        try:
            yield from profile_details(root, profile, previous)
        except Unavailable as exc:
            yield root.unavailable(exc, pid)
    for rule in client.items("rules/search", "rules", f=RULE_FIELDS):
        yield root.record("rule", {"catalog": rule, "detail": {"rule": rule, "actives": []}}, key(rule))


def profile_details(root: Scope, profile: Object, previous: datetime | None) -> Iterator[Record]:
    pid = key(profile)
    for page in root.client.pages("rules/search", qprofile=pid, activation="true", f="actives"):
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


def project_list(client: Client) -> list[Object]:
    return list(client.components("components/search", qualifiers="TRK"))


def branches(project: Scope) -> list[Object]:
    return rows(project.client.get("project_branches/list", project=project.project), "branches")


def projects(client: Client) -> Iterator[Record]:
    metrics = [key(m) for m in metric_catalog(client)]
    for item in project_list(client):
        yield from read_project(client, item, metrics, {})


def read_project(client: Client, item: Object, metrics: list[str], state: Projects) -> Iterator[Record]:
    project = Scope(client, key(item))
    previous = state.get(project.project, Project())
    yield project.record("project", item)
    try:
        updated = yield from project_data(project, previous, metrics)
    except Unauthorized:
        raise
    except ReadError as exc:
        yield project.record("incomplete", {"reason": str(exc)})
        return
    state[project.project] = updated


def project_data(project: Scope, previous: Project, metrics: list[str]) -> Generator[Record, None, Project]:
    tasks, queue, access = yield from project_details(project, previous)
    scopes = {}
    try:
        branch_list = branches(project)
    except Unavailable as exc:
        yield project.unavailable(exc)
        branch_list = []
        scopes.update(previous.scopes)

    for branch in branch_list or [None]:
        scope = replace(project, branch=key(branch, "name")) if branch is not None else project
        if branch is not None:
            yield scope.record("branch", branch)
        name = "branch:" + scope.branch
        scopes[name] = yield from branch_data(scope, metrics, previous.scopes.get(name, Cursor()), queue)

    try:
        pulls = project.client.get("project_pull_requests/list", project=project.project)
    except Unavailable as exc:
        yield project.unavailable(exc)
        scopes.update({k: v for k, v in previous.scopes.items() if k.startswith("pull:")})
        return Project(scopes=scopes, tasks=tasks, queue=queue, task_access=access)

    for pull in rows(pulls, "pullRequests"):
        scope = replace(project, pull_request=key(pull))
        yield scope.record("pull_request", pull)
        name = "pull:" + scope.pull_request
        old = previous.scopes.get(name, Cursor())
        inventory = digest(pull)
        if inventory != old.inventory:
            yield from current_inventory(scope, metrics)
        scopes[name] = yield from findings(scope, old, inventory=inventory)
    return Project(scopes=scopes, tasks=tasks, queue=queue, task_access=access)


def project_details(scope: Scope, previous: Project) -> Generator[Record, None, tuple[Boundary, str, int]]:
    client = scope.client
    try:
        detail = client.get("components/show", component=scope.project)
        yield scope.record("project_details", detail)
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        assignment = client.get("qualitygates/get_by_project", project=scope.project)
        yield scope.record("gate_assignment", assignment)
        gate = parse(OBJECT, assignment.get("qualityGate"))
        yield scope.record("gate", client.get("qualitygates/show", name=key(gate, "name")))
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        profiles = client.get("qualityprofiles/search", project=scope.project)
        for profile in rows(profiles, "profiles"):
            yield scope.record("project_profile", profile, key(profile))
    except Unavailable as exc:
        yield scope.unavailable(exc)
    queue = previous.queue
    try:
        data = client.get("ce/component", component=scope.project)
        yield scope.record("queue", data)
        queue = digest(data)
        for task in rows(data, "queue") if queue != previous.queue else []:
            yield scope.record("task", task, key(task, "id"))
        if data.get("current") and queue != previous.queue:
            current = parse(OBJECT, data["current"])
            yield scope.record("task", current, key(current, "id"))
    except Unavailable as exc:
        yield scope.unavailable(exc)
    tasks = previous.tasks
    try:
        for task in client.items(
            "ce/activity", "tasks", component=scope.project, **since(tasks.date, "minSubmittedAt")
        ):
            submitted = timestamp(key(task, "submittedAt"))
            tid = key(task, "id")
            if not previous.tasks.contains(submitted, tid):
                yield scope.record("task", task, tid)
                tasks = tasks.advance(submitted, tid)
        access = 200
        if previous.task_access != access:
            yield scope.record("task_history", {"available": True})
    except Unavailable as exc:
        access = exc.status
        if previous.task_access != access:
            yield scope.record("task_history", {"available": False, "status": exc.status})
        tasks = previous.tasks
    return tasks, queue, access


def analysis_scope(scope: Scope, analysis: Object) -> Scope:
    return replace(
        scope, analysis=key(analysis), revision=parse(KEY, analysis["revision"]) if analysis.get("revision") else ""
    )


def branch_data(scope: Scope, metrics: list[str], old: Cursor, queue: str) -> Generator[Record, None, Cursor]:
    analyses = old.analyses
    try:
        for analysis in scope.client.items(
            "project_analyses/search", "analyses", project=scope.project, **scope.params, **since(old.analyses.date)
        ):
            date = timestamp(key(analysis, "date"))
            result = analysis_scope(scope, analysis)
            if old.analyses.contains(date, result.analysis):
                continue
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

    history = yield from metric_history(scope, metrics, old.history)
    return (yield from findings(scope, old, analyses=analyses, history=history, inventory=inventory))


def metric_history(
    scope: Scope, metrics: list[str], previous: datetime | None
) -> Generator[Record, None, datetime | None]:
    newest = previous
    try:
        for batch in batched(metrics, 15):
            for page in scope.client.pages(
                "measures/search_history",
                component=scope.project,
                metrics=",".join(batch),
                **scope.params,
                **since(previous),
            ):
                for series in rows(page, "measures"):
                    metric = key(series, "metric")
                    for point in rows(series, "history"):
                        date = key(point, "date")
                        instant = timestamp(date)
                        if previous and instant <= previous:
                            continue
                        yield scope.record("metric_history", {"metric": metric, "point": point}, metric, date)
                        newest = max(newest, instant) if newest else instant
    except Unavailable as exc:
        yield scope.unavailable(exc)
        return previous
    return newest


def search(scope: Scope, group: str, floor: datetime | None = None, **filters: str) -> Iterator[Object]:
    path = group + "/search"
    params: Params = {"project": scope.project, **scope.params}
    if group == "issues":
        params = {
            "components": scope.project,
            "additionalFields": "_all",
            "s": "UPDATE_DATE",
            "asc": "false",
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
        raise ReadError(f"Incomplete results for {path}")


def large_search(scope: Scope, group: str, total: int, params: Params, filters: dict[str, str]) -> Iterator[Object]:
    seen: set[str] = set()
    for index in range(1, (total + 99) // 100 + 1):
        page = scope.client.get(group + "/list", project=scope.project, **scope.params, **filters, p=index, ps=100)
        keys = [key(item) for item in rows(page, group)]
        if not keys or len(set(keys)) != len(keys) or seen.intersection(keys):
            raise ReadError(f"Unstable {group} index")
        seen.update(keys)
        for batch in batched(keys, 50):
            selected = scope.client.items(group + "/search", group, **params, **{group: ",".join(batch)})
            details = list(selected)
            if {key(item) for item in details} != set(batch):
                raise ReadError(f"Incomplete {group} details")
            yield from details
    if len(seen) != total:
        raise ReadError(f"Incomplete {group} index")


def findings(
    scope: Scope, old: Cursor, *, inventory: str, analyses: Boundary | None = None, history: datetime | None = None
) -> Generator[Record, None, Cursor]:
    client = scope.client
    client.server_date = None
    recent = {}
    seen = set()
    available = True
    for group, field, values in (
        ("issues", "resolved", ("false", "true")),
        ("hotspots", "status", ("TO_REVIEW", "REVIEWED")),
    ):
        for value in values:
            try:
                for item in search(scope, group, old.floor, **{field: value}):
                    updated = finding_time(item)
                    if old.floor and updated < old.floor:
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
