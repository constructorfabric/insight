import json
import logging
from collections.abc import Generator
from datetime import datetime

from source_sonarqube.api import OBJECT, PAGE, Object, ReadError, Unavailable, key, parse, rows
from source_sonarqube.cursors import OVERLAP, Project, digest, since, timestamp
from source_sonarqube.records import Record, Scope

LOGGER = logging.getLogger(__name__)


def project_details(scope: Scope, previous: Project, limit: int) -> Generator[Record, None, Project]:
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
    pending = {}
    try:
        data = client.get("ce/component", component=scope.project)
        yield scope.record("queue", data)
        queue = digest(data)
        if queue != previous.queue:
            pending = {key(task, "id"): task for task in rows(data, "queue")}
            if data.get("current"):
                current = parse(OBJECT, data["current"])
                pending[key(current, "id")] = current
    except Unavailable as exc:
        yield scope.unavailable(exc)
    try:
        updated = yield from task_history(scope, previous, limit, pending)
    except Unavailable as exc:
        if previous.task_access != exc.status:
            yield scope.record("task_history", {"available": False, "status": exc.status})
        updated = previous.model_copy(update={"task_access": exc.status})
    for identifier, task in pending.items():
        yield scope.record("task", task, identifier)
    return updated.model_copy(update={"queue": queue})


def task_history(
    scope: Scope, previous: Project, limit: int, pending: dict[str, Object]
) -> Generator[Record, None, Project]:
    boundary = previous.tasks
    floor = boundary.date - OVERLAP if boundary.date else None
    recent: dict[str, datetime] = previous.recent_tasks.copy()
    if boundary.date:
        recent.update(dict.fromkeys(boundary.ids, boundary.date))
    count = 0
    for data in scope.client.pages("ce/activity", component=scope.project, **since(floor, "minSubmittedAt")):
        paging = parse(PAGE, data).paging
        if not paging:
            raise ReadError("Missing task pagination")
        for task in rows(data, "tasks"):
            count += 1
            submitted = timestamp(key(task, "submittedAt"))
            identifier = key(task, "id")
            pending.pop(identifier, None)
            if identifier in recent or (floor and submitted < floor):
                continue
            yield scope.record("task", task, identifier)
            recent[identifier] = submitted
            boundary = boundary.advance(submitted, identifier)
        if paging.pageIndex * paging.pageSize >= limit:
            break
    if count != min(limit, paging.total):
        raise ReadError("Incomplete results for ce/activity")
    if paging.total > limit:
        fields = {"project": scope.project, "limit": limit, "total": paging.total}
        LOGGER.warning(json.dumps({"message": "The source truncated task history.", **fields}), extra=fields)
        yield scope.record("task_history", {"available": True, "truncated": True})
    elif previous.task_access != 200:
        yield scope.record("task_history", {"available": True})
    if boundary.date:
        cutoff = boundary.date - OVERLAP
        recent = {k: t for k, t in recent.items() if t >= cutoff}
    return previous.model_copy(update={"tasks": boundary, "recent_tasks": recent, "task_access": 200})
