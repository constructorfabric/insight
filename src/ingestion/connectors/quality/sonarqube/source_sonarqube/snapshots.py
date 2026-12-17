import json
from collections.abc import Iterator
from dataclasses import replace
from itertools import batched
from tempfile import TemporaryFile

from pydantic import BaseModel, Field, TypeAdapter

from source_sonarqube.api import Client, Object, ReadError, Unavailable, key, parse, rows
from source_sonarqube.projects import (
    analysis_scope,
    branches,
    component_measures,
    current_inventory,
    current_measures,
    metric_catalog,
    project_list,
)
from source_sonarqube.records import Record, Scope

RANGE = 500
MAX_LINES = 2_000_000
MAX_SNAPSHOT_BYTES = 8 * 1024**3


class Coverage(BaseModel, frozen=True):
    line: int = Field(gt=0)
    lineHits: int | None = None
    conditions: int | None = None
    coveredConditions: int | None = None
    scmRevision: str | None = None
    scmAuthor: str | None = Field(default=None, exclude=True)
    scmDate: str | None = Field(default=None, exclude=True)
    isNew: bool | None = None
    duplicated: bool | None = None


LENGTH = TypeAdapter(int)
LINES = TypeAdapter(list[Coverage])
SCM = TypeAdapter(list[tuple[int, str | None, str | None, str | None]])
RECORD = TypeAdapter(Record)


def line_data(scope: Scope, file: str, expected_lines: int | None) -> Iterator[Record]:
    blame = []
    start = 1
    while start <= MAX_LINES + 1:
        bounds = {"from": start, "to": start + RANGE - 1}
        data = scope.client.get("sources/lines", key=file, **scope.params, **bounds)
        lines = parse(LINES, data.get("sources"))
        if not lines:
            break
        end = start + len(lines) - 1
        if end > MAX_LINES or len(lines) > RANGE:
            raise ReadError("File exceeds line limit")
        bounds["to"] = end
        changes = []
        if scope.is_main:
            scm = scope.client.get("sources/scm", key=file, grouped="false", commits_by_line="true", **bounds)
            changes = parse(SCM, scm.get("scm"))
        if not changes:
            changes = [(line.line, line.scmAuthor, line.scmDate, line.scmRevision) for line in lines]
        expected = list(range(start, end + 1))
        if [line.line for line in lines] != expected or [change[0] for change in changes] != expected:
            raise ReadError("Line coverage and blame ranges must be contiguous")
        for line, change in zip(lines, changes, strict=True):
            if line.scmRevision and change[3] and line.scmRevision != change[3]:
                raise ReadError("Coverage and blame revisions differ")
            yield scope.record("coverage", line.model_dump(exclude_none=True), file=file, line=line.line)
        blame.extend(changes)
        start = end + 1
        if expected_lines is not None and end >= expected_lines:
            break
    if expected_lines is not None and len(blame) != expected_lines:
        raise ReadError("Incomplete file coverage")
    yield scope.record("blame", {"scm": [list(entry) for entry in blame]}, file=file)
    duplicate = scope.client.get("duplications/show", key=file, **scope.params)
    rows(duplicate, "duplications")
    yield scope.record("duplication", duplicate, file=file)


def snapshot_rows(scope: Scope, metrics: list[Object]) -> Iterator[Record]:
    bulk = [key(m) for m in metrics if m.get("type") != "DATA"]
    single = [key(m) for m in metrics if m.get("type") == "DATA"]
    lengths: dict[str, int] = {}
    yield from current_measures(scope, bulk + single)
    for batch in batched(bulk, 15):
        components = scope.client.items(
            "measures/component_tree",
            "components",
            component=scope.project,
            qualifiers="FIL",
            strategy="all",
            metricKeys=",".join(batch),
            **scope.params,
        )
        for component in components:
            for measure in rows(component, "measures"):
                if key(measure, "metric") == "lines" and measure.get("value") is not None:
                    lengths[key(component)] = parse(LENGTH, measure["value"])
                yield scope.record("measure", measure, key(measure, "metric"), file=key(component))
    for component in scope.client.items(
        "components/tree", "components", component=scope.project, strategy="all", **scope.params
    ):
        file = key(component)
        yield scope.record("component", component, file=file)
        if key(component, "qualifier") not in {"FIL", "UTS"}:
            continue
        expected = lengths.get(file)
        for measure in component_measures(scope, single if component["qualifier"] == "FIL" else bulk + single, file):
            if key(measure, "metric") == "lines" and measure.get("value") is not None:
                expected = parse(LENGTH, measure["value"])
            yield scope.record("measure", measure, key(measure, "metric"), file=file)
        yield from line_data(scope, file, expected)


def current(scope: Scope) -> Scope | None:
    page = scope.client.get("project_analyses/search", project=scope.project, ps=1, p=1, **scope.params)
    analyses = rows(page, "analyses")
    return analysis_scope(scope, analyses[0]) if analyses else None


def snapshot(scope: Scope, metrics: list[Object], state: dict[str, str]) -> Iterator[Record]:
    partition = json.dumps([scope.project, scope.branch])
    result = current(scope)
    if result is None or state.get(partition) == result.analysis:
        return
    with TemporaryFile() as spool:
        count = 0
        for record in snapshot_rows(result, metrics):
            spool.write(RECORD.dump_json(record) + b"\n")
            if spool.tell() > MAX_SNAPSHOT_BYTES:
                raise ReadError("Snapshot exceeds temporary storage limit")
            count += 1
        if current(scope) != result:
            yield result.record("incomplete", {"reason": "analysis_changed"})
            return
        spool.seek(0)
        for raw in spool:
            yield RECORD.validate_json(raw)
        yield result.record("complete", {"records": count})
        state[partition] = result.analysis


def snapshots(client: Client, state: dict[str, str]) -> Iterator[Record]:
    metrics = metric_catalog(client)
    for project in project_list(client):
        root = Scope(client, key(project))
        try:
            scopes = [replace(root, branch=key(b, "name"), is_main=b.get("isMain") is True) for b in branches(root)]
        except Unavailable:
            scopes = []
        for scope in scopes or [replace(root, is_main=True)]:
            try:
                yield from snapshot(scope, metrics, state)
            except Unavailable as exc:
                yield scope.unavailable(exc)
                if exc.path in {"sources/lines", "sources/scm", "duplications/show"}:
                    yield from current_inventory(scope, [key(metric) for metric in metrics])
