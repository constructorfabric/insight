import logging
import sys
from collections.abc import Callable, Iterator, Mapping
from datetime import datetime, timedelta
from pathlib import Path
from typing import TypedDict

from airbyte_cdk.entrypoint import launch
from airbyte_cdk.models import ConnectorSpecification, SyncMode
from airbyte_cdk.sources import AbstractSource
from airbyte_cdk.sources.streams import CheckpointMixin, Stream
from pydantic import AwareDatetime, TypeAdapter, ValidationError

from source_sonarqube.api import OBJECT, Client, Config, Object, ReadError, invalid, parse, rows
from source_sonarqube.catalogue import catalogue, metric_catalog
from source_sonarqube.cursors import PROJECTS, Projects
from source_sonarqube.projects import Job, ProjectReader, projects
from source_sonarqube.records import Record, Scope
from source_sonarqube.snapshots import Failures, partitions, snapshot, snapshots

STATE = TypeAdapter(dict[str, str])
FAILURES = TypeAdapter(Failures)


def client_for(config: Mapping[str, object]) -> Client:
    try:
        return Client(Config.model_validate(config))
    except ValidationError as exc:
        raise invalid(exc, Config.model_json_schema()) from None


class Bronze(Stream):
    primary_key = "unique_key"

    def __init__(self, client: Client, name: str, reader: Callable[[Client], Iterator[Record]]) -> None:
        self.client = client
        self.name = name
        self.reader = reader

    def get_json_schema(self) -> Object:
        fields = (
            "insight_tenant_id",
            "insight_source_id",
            "unique_key",
            "project_key",
            "branch",
            "pull_request",
            "analysis_id",
            "revision",
            "record_type",
            "file_key",
            "metadata",
        )
        props: Object = {name: {"type": "string"} for name in fields}
        props["line_number"] = {"type": ["null", "integer"]}
        return {"type": "object", "properties": props}

    def read_records(self, sync_mode: SyncMode, **kwargs: object) -> Iterator[Record]:
        yield from self.reader(self.client)

    def get_error_display_message(self, exception: BaseException) -> str | None:
        return str(exception) if isinstance(exception, ReadError) else None


class ProjectData(Bronze, CheckpointMixin):
    cursor_field = "project_key"

    def __init__(self, client: Client) -> None:
        super().__init__(client, "project_data", projects)
        self.state = {}

    @property
    def state(self) -> Object:
        return self._checkpoint

    @state.setter
    def state(self, value: Mapping[str, object]) -> None:
        self._projects: Projects = parse(PROJECTS, value.get("projects", {}))
        self._save()

    def _save(self) -> None:
        self._checkpoint = {"projects": PROJECTS.dump_python(self._projects, mode="json")}

    def stream_slices(self, *, sync_mode: SyncMode = SyncMode.incremental, **kwargs: object) -> Iterator[Job]:
        if sync_mode == SyncMode.full_refresh:
            self.state = {}
        self._reader = ProjectReader(self.client, self._projects)
        empty = True
        for job in self._reader.jobs():
            empty = False
            yield job
        if empty:
            self._save()
            yield Job(project="", group="", data={}, last=True)

    def read_records(
        self, sync_mode: SyncMode, *, stream_slice: Job | None = None, **kwargs: object
    ) -> Iterator[Record]:
        slices = self.stream_slices(sync_mode=sync_mode) if stream_slice is None else [stream_slice]
        for job in slices:
            if job and job["project"]:
                yield from self._reader.read(job)
                self._save()


class Catalogue(Bronze, CheckpointMixin):
    cursor_field = "unique_key"

    def __init__(self, client: Client) -> None:
        super().__init__(client, "catalogue", catalogue)
        self.state = {}

    @property
    def state(self) -> Object:
        return {"last_read": self._last.isoformat() if self._last else None}

    @state.setter
    def state(self, value: Mapping[str, object]) -> None:
        self._last: datetime | None = parse(TypeAdapter(AwareDatetime | None), value.get("last_read"))

    def read_records(self, sync_mode: SyncMode, **kwargs: object) -> Iterator[Record]:
        if sync_mode == SyncMode.full_refresh:
            self.state = {}
        self.client.server_date = None
        self.client.get("metrics/search", p=1, ps=1)
        started = self.client.server_date
        if not started:
            raise ReadError("Missing SonarQube server date")
        if self._last and started < self._last + timedelta(days=1):
            return
        if (yield from catalogue(self.client, self._last)):
            self._last = started


class Partition(TypedDict):
    project: str
    branch: str
    is_main: bool
    error: str | None


class Snapshots(Bronze, CheckpointMixin):
    cursor_field = "analysis_id"

    def __init__(self, client: Client) -> None:
        self.state = {}
        super().__init__(client, "file_snapshots", self.read_snapshots)

    @property
    def state(self) -> Object:
        return self._checkpoint

    def _save(self) -> None:
        self._checkpoint = {
            "last_analysis": self._state.copy(),
            "failed_analysis": FAILURES.dump_python(self._failed, mode="json", exclude_defaults=True),
        }

    @state.setter
    def state(self, value: Mapping[str, object]) -> None:
        self._state = parse(STATE, value.get("last_analysis", {}))
        self._failed: Failures = parse(FAILURES, value.get("failed_analysis", {}))
        self._save()

    def stream_slices(self, *, sync_mode: SyncMode = SyncMode.incremental, **kwargs: object) -> Iterator[Partition]:
        if sync_mode == SyncMode.full_refresh:
            self.state = {}
        self._metrics = metric_catalog(self.client)
        empty = True
        for scope, error in partitions(self.client, self._state, self._failed):
            empty = False
            yield Partition(project=scope.project, branch=scope.branch, is_main=scope.is_main, error=error)
        if empty:
            self._save()
            yield Partition(project="", branch="", is_main=False, error=None)

    def read_records(
        self, sync_mode: SyncMode, *, stream_slice: Partition | None = None, **kwargs: object
    ) -> Iterator[Record]:
        if stream_slice is None:
            if sync_mode == SyncMode.full_refresh:
                self.state = {}
            yield from super().read_records(sync_mode)
            return
        if not stream_slice["project"]:
            return
        scope = Scope(self.client, stream_slice["project"], stream_slice["branch"], is_main=stream_slice["is_main"])
        if error := stream_slice["error"]:
            yield scope.incomplete(error)
        else:
            yield from snapshot(scope, self._metrics, self._state, self._failed)
        self._save()

    def read_snapshots(self, client: Client) -> Iterator[Record]:
        yield from snapshots(client, self._state, self._failed)
        self._save()


class SonarQube(AbstractSource):
    def spec(self, logger: logging.Logger) -> ConnectorSpecification:
        return ConnectorSpecification(**OBJECT.validate_json(Path(__file__).with_name("spec.json").read_bytes()))

    def check_connection(self, logger: logging.Logger, config: Mapping[str, object]) -> tuple[bool, str | None]:
        try:
            client = client_for(config)
            rows(client.get("components/search", qualifiers="TRK", ps=1), "components")
        except ReadError as exc:
            return False, str(exc)
        return True, None

    def streams(self, config: Mapping[str, object]) -> list[Stream]:
        client = client_for(config)
        return [ProjectData(client), Snapshots(client), Catalogue(client)]


def main() -> None:
    launch(SonarQube(), sys.argv[1:])


if __name__ == "__main__":
    main()
