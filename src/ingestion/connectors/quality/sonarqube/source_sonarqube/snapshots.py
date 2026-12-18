import json
from collections.abc import Iterable, Iterator
from contextlib import contextmanager
from dataclasses import replace
from itertools import batched
from tempfile import TemporaryFile
from typing import BinaryIO

from pydantic import BaseModel, Field, TypeAdapter

from source_sonarqube.api import (
    Client,
    Identifier,
    Object,
    ReadError,
    RetriesExhausted,
    Unauthorized,
    Unavailable,
    key,
    parse,
    rows,
)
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
MAX_ANALYSIS_FAILURES = 3


class FailedAnalysis(BaseModel, frozen=True):
    analysis_id: Identifier
    count: int = Field(strict=True, ge=1, le=MAX_ANALYSIS_FAILURES)


type Failures = dict[str, FailedAnalysis]


def failure_count(failed: Failures, partition: str, analysis_id: str) -> int:
    previous = failed.get(partition)
    if previous is None or previous.analysis_id != analysis_id:
        return 0
    return previous.count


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


@contextmanager
def file_context(file: str) -> Iterator[None]:
    try:
        yield
    except ReadError as exc:
        exc.file_key = file
        raise


def file_measures(scope: Scope, file: str, measures: Iterable[Object], lengths: dict[str, int]) -> Iterator[Record]:
    for measure in measures:
        metric = key(measure, "metric")
        if metric == "lines" and measure.get("value") is not None:
            lengths[file] = parse(LENGTH, measure["value"])
        yield scope.record("measure", measure, metric, file=file)


def snapshot_rows(scope: Scope, metrics: list[Object]) -> Iterator[Record]:
    bulk = [key(m) for m in metrics if m.get("type") != "DATA"]
    single = [key(m) for m in metrics if m.get("type") == "DATA"]
    lengths: dict[str, int] = {}
    yield from current_measures(scope, bulk + single)
    for batch in batched(bulk, 15):
        components = scope.client.components(
            "measures/component_tree",
            component=scope.project,
            qualifiers="FIL",
            strategy="all",
            metricKeys=",".join(batch),
            **scope.params,
        )
        for component in components:
            file = key(component)
            with file_context(file):
                yield from file_measures(scope, file, rows(component, "measures"), lengths)

    for component in scope.client.components(
        "components/tree", component=scope.project, strategy="all", **scope.params
    ):
        file = key(component)
        yield scope.record("component", component, file=file)
        with file_context(file):
            qualifier = key(component, "qualifier")
            if qualifier not in {"FIL", "UTS"}:
                continue
            measures = component_measures(scope, single if qualifier == "FIL" else bulk + single, file)
            yield from file_measures(scope, file, measures, lengths)
            yield from line_data(scope, file, lengths.get(file))


def current_analysis(scope: Scope) -> Object | None:
    page = scope.client.get("project_analyses/search", project=scope.project, ps=1, p=1, **scope.params)
    analyses = rows(page, "analyses")
    return analyses[0] if analyses else None


def current(scope: Scope) -> Scope | None:
    analysis = current_analysis(scope)
    return analysis_scope(scope, analysis) if analysis is not None else None


def buffer_rows(spool: BinaryIO, records: Iterator[Record]) -> int:
    count = 0
    for record in records:
        spool.write(RECORD.dump_json(record) + b"\n")
        if spool.tell() > MAX_SNAPSHOT_BYTES:
            raise ReadError("Snapshot exceeds temporary storage limit")
        count += 1
    spool.seek(0)
    return count


def partitions(client: Client) -> Iterator[Scope]:
    for project in project_list(client):
        root = Scope(client, key(project))
        try:
            scopes = [replace(root, branch=key(b, "name"), is_main=b.get("isMain") is True) for b in branches(root)]
        except Unavailable:
            scopes = []
        yield from scopes or [replace(root, is_main=True)]


def incomplete(result: Scope, error: ReadError, partition: str, failed: Failures) -> Iterator[Record]:
    try:
        latest = current(result)
    except Unavailable as exc:
        yield result.unavailable(exc)
        return
    except (RetriesExhausted, Unauthorized):
        raise
    except ReadError as exc:
        yield result.record("incomplete", {"reason": str(exc)})
        return

    if not result.analysis:
        yield result.record("incomplete", {"reason": str(error)})
        return
    if latest != result:
        yield result.record("incomplete", {"reason": "analysis_changed"})
        return

    metadata: Object = {"reason": str(error)}
    if error.file_key is not None:
        metadata["file_key"] = error.file_key
    yield result.record("incomplete", metadata)
    count = failure_count(failed, partition, result.analysis) + 1
    failed[partition] = FailedAnalysis(analysis_id=result.analysis, count=count)


def snapshot(scope: Scope, metrics: list[Object], state: dict[str, str], failed: Failures) -> Iterator[Record]:
    partition = json.dumps([scope.project, scope.branch])
    result = scope
    try:
        analysis = current_analysis(scope)
        if analysis is None:
            return
        result = analysis_scope(scope, analysis)
        if result.analysis == state.get(partition):
            return
        if failure_count(failed, partition, result.analysis) >= MAX_ANALYSIS_FAILURES:
            return

        with TemporaryFile() as spool:
            count = buffer_rows(spool, snapshot_rows(result, metrics))
            if current(scope) != result:
                yield result.record("incomplete", {"reason": "analysis_changed"})
                return
            for raw in spool:
                yield RECORD.validate_json(raw)

        yield result.record("complete", {"records": count, "date": analysis.get("date")})
        state[partition] = result.analysis
        failed.pop(partition, None)
    except Unavailable as exc:
        yield scope.unavailable(exc)
        if exc.path in {"sources/lines", "sources/scm", "duplications/show"}:
            yield from current_inventory(scope, [key(metric) for metric in metrics])
    except (RetriesExhausted, Unauthorized):
        raise
    except ReadError as exc:
        yield from incomplete(result, exc, partition, failed)


def snapshots(client: Client, state: dict[str, str], failed: Failures | None = None) -> Iterator[Record]:
    metrics = metric_catalog(client)
    failures = {} if failed is None else failed
    for scope in partitions(client):
        yield from snapshot(scope, metrics, state, failures)
