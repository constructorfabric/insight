from __future__ import annotations

import os
import ssl
import sys
import time
import urllib.error
import urllib.parse
from datetime import datetime
from pathlib import Path
from typing import Literal
from uuid import UUID

from airbyte_admission import Page
from airbyte_launch import CANCEL, Cancellation
from airbyte_resources import Response, parse
from api_response import transient_error
from capacity_lease import Kubernetes
from pydantic import Field

INSTANCE = "insight.cyberfabric.com/sync-instance"
ADMISSION = "insight.cyberfabric.com/sync-admission"
MAX_PAGES = 10

Result = Literal["admitted", "coalesced"]


class Metadata(Response):
    name: str
    uid: UUID
    version: str = Field(alias="resourceVersion")
    created: datetime = Field(alias="creationTimestamp")
    labels: dict[str, str] = Field(default_factory=dict)
    annotations: dict[str, str] = Field(default_factory=dict)


class Status(Response):
    finished: datetime | None = Field(default=None, alias="finishedAt")
    phase: str | None = None


class Workflow(Response):
    metadata: Metadata
    status: Status = Status()


def overlaps(current: Workflow, other: Workflow) -> bool:
    return (
        other.metadata.uid != current.metadata.uid
        and other.metadata.annotations.get(ADMISSION) == "admitted"
        and (
            other.status.finished is None
            or (other.status.phase == "Succeeded" and other.status.finished >= current.metadata.created)
            or (
                CANCEL in other.metadata.annotations
                and not parse(Cancellation, other.metadata.annotations[CANCEL]).terminating
            )
        )
    )


def admit(api: Kubernetes, path: str, name: str, uid: UUID) -> Result:
    resource = f"{path}/{name}"
    current = api.read(resource, Workflow)
    metadata = current.metadata
    if metadata.uid != uid:
        raise RuntimeError("The workflow identity changed")
    existing = metadata.annotations.get(ADMISSION)
    if existing == "admitted":
        return "admitted"
    if existing == "coalesced":
        return "coalesced"
    instance = metadata.labels.get(INSTANCE)
    if not instance:
        raise RuntimeError("The workflow is missing its sync instance")

    result: Result = "admitted"
    query = {"labelSelector": f"{INSTANCE}={instance}", "limit": "100"}
    for _ in range(MAX_PAGES):
        page = api.read(f"{path}?{urllib.parse.urlencode(query)}", Page[Workflow])
        if any(overlaps(current, entry) for entry in page.items):
            result = "coalesced"
            break
        if not page.metadata.token:
            break
        query["continue"] = page.metadata.token
    else:
        raise RuntimeError("The sync instance has too many workflows")

    api.read(
        resource,
        Workflow,
        {"metadata": {"uid": str(uid), "resourceVersion": metadata.version, "annotations": {ADMISSION: result}}},
    )
    return result


def main() -> None:
    service_account = Path("/var/run/secrets/kubernetes.io/serviceaccount")
    api = Kubernetes(ssl.create_default_context(cafile=service_account / "ca.crt"), service_account / "token")
    namespace = os.environ["WORKFLOW_NAMESPACE"]
    path = f"/apis/argoproj.io/v1alpha1/namespaces/{namespace}/workflows"
    name = os.environ["WORKFLOW_NAME"]
    uid = UUID(os.environ["WORKFLOW_UID"])
    for attempt in range(3):
        try:
            result = admit(api, path, name, uid)
        except OSError as error:
            conflict = isinstance(error, urllib.error.HTTPError) and error.code == 409
            if attempt == 2 or not (conflict or transient_error(error)):
                raise
            time.sleep(attempt + 1)
        else:
            sys.stdout.write(result)
            return


if __name__ == "__main__":
    main()
