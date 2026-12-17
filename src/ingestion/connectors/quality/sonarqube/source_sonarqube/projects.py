import hashlib
import json
from collections.abc import Iterator
from dataclasses import replace
from itertools import batched

from source_sonarqube.api import KEY, OBJECT, PAGE, Client, Object, Params, ReadError, Unavailable, key, parse, rows
from source_sonarqube.records import Record, Scope

SEARCH_LIMIT = 10_000


def metric_catalog(client: Client) -> list[Object]:
    return list(client.items("metrics/search", "metrics"))


def catalogue(client: Client) -> Iterator[Record]:
    root = Scope(client)
    for metric in metric_catalog(client):
        yield root.record("metric", metric, key(metric))
    for profile in rows(client.get("qualityprofiles/search"), "profiles"):
        pid = key(profile)
        yield root.record("profile", profile, pid)
        try:
            yield from profile_details(root, profile)
        except Unavailable as exc:
            yield root.unavailable(exc, pid)
    for rule in client.items("rules/search", "rules"):
        rid = key(rule)
        try:
            detail = client.get("rules/show", key=rid)
        except Unavailable as exc:
            yield root.unavailable(exc, rid)
            yield root.record("rule_summary", rule, rid)
            continue
        yield root.record("rule", {"catalog": rule, "detail": detail}, rid)


def profile_details(root: Scope, profile: Object) -> Iterator[Record]:
    pid = key(profile)
    for page in root.client.pages("rules/search", qprofile=pid, activation="true", f="actives"):
        active = parse(OBJECT, page.get("actives", {}))
        for rule in rows(page, "rules"):
            rid = key(rule)
            yield root.record("active_rule", {"profile": pid, "rule": rid, "settings": rows(active, rid)}, pid, rid)
    for event in root.client.items(
        "qualityprofiles/changelog", "events", qualityProfile=key(profile, "name"), language=key(profile, "language")
    ):
        digest = hashlib.sha256(json.dumps(event, sort_keys=True).encode()).hexdigest()
        yield root.record("profile_change", {"profile": pid, "event": event}, pid, digest)


def project_list(client: Client) -> Iterator[Object]:
    yield from client.items("components/search", "components", qualifiers="TRK")


def branches(project: Scope) -> list[Object]:
    return rows(project.client.get("project_branches/list", project=project.project), "branches")


def projects(client: Client) -> Iterator[Record]:
    metrics = [key(m) for m in metric_catalog(client)]
    for item in project_list(client):
        project = Scope(client, key(item))
        yield project.record("project", item)
        yield from project_details(project)
        try:
            branch_list = branches(project)
        except Unavailable as exc:
            yield project.unavailable(exc)
            branch_list = []
        for branch in branch_list:
            scope = replace(project, branch=key(branch, "name"))
            yield scope.record("branch", branch)
            yield from branch_data(scope, metrics)
        if not branch_list:
            yield from branch_data(project, metrics)
        try:
            pulls = client.get("project_pull_requests/list", project=project.project)
        except Unavailable as exc:
            yield project.unavailable(exc)
            continue
        for pull in rows(pulls, "pullRequests"):
            scope = replace(project, pull_request=key(pull))
            yield scope.record("pull_request", pull)
            yield from findings(scope)
            yield from current_inventory(scope, metrics)


def project_details(scope: Scope) -> Iterator[Record]:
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
    try:
        data = client.get("ce/component", component=scope.project)
        yield scope.record("queue", data)
        for task in rows(data, "queue"):
            yield scope.record("task", task, key(task, "id"))
        if data.get("current"):
            current = parse(OBJECT, data["current"])
            yield scope.record("task", current, key(current, "id"))
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        for task in client.items("ce/activity", "tasks", component=scope.project):
            yield scope.record("task", task, key(task, "id"))
        yield scope.record("task_history", {"available": True})
    except Unavailable as exc:
        yield scope.record("task_history", {"available": False, "status": exc.status})


def analysis_scope(scope: Scope, analysis: Object) -> Scope:
    return replace(
        scope, analysis=key(analysis), revision=parse(KEY, analysis["revision"]) if analysis.get("revision") else ""
    )


def branch_data(scope: Scope, metrics: list[str]) -> Iterator[Record]:
    client = scope.client
    has_analysis = False
    try:
        for analysis in client.items("project_analyses/search", "analyses", project=scope.project, **scope.params):
            has_analysis = True
            result = analysis_scope(scope, analysis)
            yield result.record("analysis", analysis)
            try:
                status = client.get("qualitygates/project_status", analysisId=result.analysis)
                yield result.record("gate_result", status)
            except Unavailable as exc:
                yield result.unavailable(exc, result.analysis)
    except Unavailable as exc:
        yield scope.unavailable(exc)
    if not has_analysis:
        yield from current_inventory(scope, metrics)
    try:
        for batch in batched(metrics, 15):
            for page in client.pages(
                "measures/search_history", component=scope.project, metrics=",".join(batch), **scope.params
            ):
                for series in rows(page, "measures"):
                    metric = key(series, "metric")
                    for point in rows(series, "history"):
                        yield scope.record(
                            "metric_history", {"metric": metric, "point": point}, metric, key(point, "date")
                        )
    except Unavailable as exc:
        yield scope.unavailable(exc)
    yield from findings(scope)


def search(scope: Scope, group: str, **filters: str) -> Iterator[Object]:
    path = group + "/search"
    params: Params = {"project": scope.project, **scope.params}
    if group == "issues":
        params = {"components": scope.project, "additionalFields": "_all", **scope.params}
    seen: set[str] = set()
    for data in scope.client.pages(path, **params, **filters):
        page = parse(PAGE, data)
        total = page.paging.total if page.paging else page.total
        if total is None:
            raise ReadError("Missing search total")
        if total > SEARCH_LIMIT:
            yield from large_search(scope, group, total, params, filters)
            return
        for item in rows(data, group):
            seen.add(key(item))
            yield item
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


def findings(scope: Scope) -> Iterator[Record]:
    client = scope.client
    for resolved in ("false", "true"):
        try:
            for issue in search(scope, "issues", resolved=resolved):
                iid = key(issue)
                yield scope.record("issue", issue, iid)
                try:
                    changes = client.get("issues/changelog", issue=iid)
                    yield scope.record("issue_history", {"issue": iid, "changes": changes}, iid)
                except Unavailable as exc:
                    yield scope.unavailable(exc, iid)
        except Unavailable as exc:
            yield scope.unavailable(exc, resolved)
    for status in ("TO_REVIEW", "REVIEWED"):
        try:
            for hotspot in search(scope, "hotspots", status=status):
                hid = key(hotspot)
                yield scope.record("hotspot", hotspot, hid)
                try:
                    yield scope.record("hotspot_review", client.get("hotspots/show", hotspot=hid), hid)
                except Unavailable as exc:
                    yield scope.unavailable(exc, hid)
        except Unavailable as exc:
            yield scope.unavailable(exc, status)


def current_inventory(scope: Scope, metrics: list[str]) -> Iterator[Record]:
    try:
        yield from current_measures(scope, metrics)
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        for component in scope.client.items(
            "components/tree", "components", component=scope.project, strategy="all", **scope.params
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
