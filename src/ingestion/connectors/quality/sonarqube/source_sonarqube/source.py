import logging
import sys
from collections.abc import Callable, Iterator, Mapping
from pathlib import Path
from typing import TypedDict

from airbyte_cdk.entrypoint import launch
from airbyte_cdk.models import ConnectorSpecification, SyncMode
from airbyte_cdk.sources import AbstractSource
from airbyte_cdk.sources.streams import CheckpointMixin, Stream
from pydantic import TypeAdapter, ValidationError

from source_sonarqube.api import OBJECT, Client, Config, Object, ReadError, invalid, parse, rows
from source_sonarqube.projects import catalogue, metric_catalog, projects
from source_sonarqube.records import Record, Scope
from source_sonarqube.snapshots import Failures, partitions, snapshot, snapshots

STATE = TypeAdapter(dict[str, str])
FAILURES = TypeAdapter(Failures)


def client_for(config: Mapping[str, object]) -> Client:
    try:
        return Client(Config.model_validate(config))
    except ValidationError as exc:
        raise invalid(exc) from None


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


class Partition(TypedDict):
    project: str
    branch: str
    is_main: bool


class Snapshots(Bronze, CheckpointMixin):
    cursor_field = "analysis_id"

    def __init__(self, client: Client) -> None:
        self._state: dict[str, str] = {}
        self._failed: Failures = {}
        super().__init__(client, "file_snapshots", self.read_snapshots)

    @property
    def state(self) -> Object:
        return {"last_analysis": self._state.copy(), "failed_analysis": FAILURES.dump_python(self._failed, mode="json")}

    @state.setter
    def state(self, value: Mapping[str, object]) -> None:
        self._state = parse(STATE, value.get("last_analysis", {}))
        self._failed = parse(FAILURES, value.get("failed_analysis", {}))

    def stream_slices(self, **kwargs: object) -> Iterator[Partition]:
        self._metrics = metric_catalog(self.client)
        for scope in partitions(self.client):
            yield Partition(project=scope.project, branch=scope.branch, is_main=scope.is_main)

    def read_records(
        self, sync_mode: SyncMode, *, stream_slice: Partition | None = None, **kwargs: object
    ) -> Iterator[Record]:
        if stream_slice is None:
            yield from super().read_records(sync_mode)
            return
        scope = Scope(self.client, **stream_slice)
        yield from snapshot(scope, self._metrics, self._state, self._failed)

    def read_snapshots(self, client: Client) -> Iterator[Record]:
        yield from snapshots(client, self._state, self._failed)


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
        return [Bronze(client, "project_data", projects), Snapshots(client), Bronze(client, "catalogue", catalogue)]


def main() -> None:
    launch(SonarQube(), sys.argv[1:])


if __name__ == "__main__":
    main()
