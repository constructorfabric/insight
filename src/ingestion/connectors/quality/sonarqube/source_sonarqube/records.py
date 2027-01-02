import json
from dataclasses import dataclass, replace

from source_sonarqube.api import Client, Object, Params, Unavailable

type Record = dict[str, str | int | None]


@dataclass(frozen=True)
class Scope:
    client: Client
    project: str = ""
    branch: str = ""
    pull_request: str = ""
    analysis: str = ""
    revision: str = ""
    is_main: bool = False

    @property
    def params(self) -> Params:
        if self.pull_request:
            return {"pullRequest": self.pull_request}
        return {"branch": self.branch} if self.branch else {}

    def record(self, kind: str, metadata: Object, *identity: str, file: str = "", line: int | None = None) -> Record:
        config = self.client.config
        ids = [self.project, self.branch, self.pull_request, self.analysis, kind, file, line, *identity]
        identity_key = json.dumps(ids, ensure_ascii=False, separators=(",", ":"))
        return {
            "insight_tenant_id": config.insight_tenant_id,
            "insight_source_id": config.insight_source_id,
            "unique_key": f"{config.insight_tenant_id}-{config.insight_source_id}-{identity_key}",
            "project_key": self.project,
            "branch": self.branch,
            "pull_request": self.pull_request,
            "analysis_id": self.analysis,
            "revision": self.revision,
            "record_type": kind,
            "file_key": file,
            "line_number": line,
            "metadata": json.dumps(metadata, ensure_ascii=False, separators=(",", ":")),
        }

    def incomplete(self, reason: str, file_key: str | None = None, *, attempt: str = "unconfirmed") -> Record:
        metadata: Object = {"reason": reason}
        if file_key is not None:
            metadata["file_key"] = file_key
        return self.record("incomplete", metadata, attempt)

    def unavailable(self, error: Unavailable, *context: str) -> Record:
        return replace(self, analysis="", revision="").record(
            "unavailable",
            {"operation": error.path, "status": error.status, "context": list(context)},
            error.path,
            *context,
        )
