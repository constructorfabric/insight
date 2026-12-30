"""Connectors response shapes — GENERATED, do not edit.

Regenerate: uv run --project tests --frozen python tests/generate_schemas.py
Source: docs/components/backend/connectors/openapi.json
"""

from __future__ import annotations

from enum import StrEnum
from typing import Any, Literal
from uuid import UUID

from pydantic import AwareDatetime, BaseModel, ConfigDict, Field, RootModel


class BundledConnector(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    name: str
    title: str


class CancelRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    execution_started_at: AwareDatetime


class ConnectionWaitKind(StrEnum):
    connection = 'connection'


class ConnectorAction(StrEnum):
    sync_now = 'sync_now'
    pause = 'pause'
    resume = 'resume'


class State(StrEnum):
    confirmed = 'confirmed'


class ConnectorConnection1(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    state: State


class State1(StrEnum):
    checking = 'checking'


class ConnectorConnection2(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    state: State1


class State2(StrEnum):
    failed = 'failed'


class ConnectorConnection3(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    part: str | None = None
    reason: str
    state: State2


class ConnectorConnection(RootModel[ConnectorConnection1 | ConnectorConnection2 | ConnectorConnection3]):
    root: ConnectorConnection1 | ConnectorConnection2 | ConnectorConnection3


class CreateRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    connector: str
    display_name: str
    fields: dict[str, Any] | None = None


class FieldType(StrEnum):
    string = 'string'
    integer = 'integer'
    boolean = 'boolean'
    array = 'array'


class ItemType(StrEnum):
    string = 'string'
    integer = 'integer'


class LockWaitKind(StrEnum):
    lock = 'lock'


class ManagedBy(StrEnum):
    connectors_api = 'connectors-api'
    operator = 'operator'


class Network(StrEnum):
    url = 'url'
    host = 'host'


class PatchRequest(BaseModel):
    """
    A JSON merge patch: an absent key keeps its value, a value replaces it, and `null` clears an optional field.
    """
    model_config = ConfigDict(
        extra='forbid',
    )
    display_name: str | None = None
    fields: dict[str, Any] | None = None


class PauseCause(StrEnum):
    """
    `admin`: an admin paused the schedule and can resume it. `operator`: the operator paused the
    schedule or suspended the tenant. `upgrade`: an upgrade paused the schedule, and the pause ends
    without an action.
    """
    operator = 'operator'
    upgrade = 'upgrade'
    admin = 'admin'


class PendingReason(StrEnum):
    no_cronworkflow = 'no_cronworkflow'
    awaiting_reconcile = 'awaiting_reconcile'
    different_schedule = 'different_schedule'


class PlacementWaitKind(StrEnum):
    placement = 'placement'


class Problem(BaseModel):
    """
    RFC 9457 problem+json. `context` varies by error category.
    """
    model_config = ConfigDict(
        extra='forbid',
    )
    context: dict[str, Any]
    detail: str
    instance: str | None = None
    status: int
    title: str
    trace_id: str | None = None
    type: str


class Receipt(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    sync_id: UUID


class RequestedSchedule(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str]
    updated_at: AwareDatetime
    updated_by: UUID


class Resources(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    airbyte_cpu_millis: int | None = Field(None, ge=0)
    airbyte_memory_bytes: int | None = Field(None, ge=0)
    dbt_cpu_millis: int | None = Field(None, ge=0)
    dbt_memory_bytes: int | None = Field(None, ge=0)
    dbt_query_memory_bytes: int | None = Field(None, ge=0)
    identity_cpu_millis: int | None = Field(None, ge=0)
    identity_memory_bytes: int | None = Field(None, ge=0)


class ScheduleOrigin(StrEnum):
    api = 'api'
    annotation = 'annotation'
    descriptor = 'descriptor'
    default = 'default'


class ScheduleRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str] = Field(..., max_length=10, min_length=1)


class ScheduleStatus(StrEnum):
    applied = 'applied'
    pending = 'pending'
    inherited = 'inherited'
    paused = 'paused'


class SecretFieldState(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    set: bool = Field(..., description='Whether the Secret holds a value for the field. The value itself is never served.')


class State3(StrEnum):
    checking = 'checking'


class Status1(BaseModel):
    """
    No connection check result exists yet for the saved settings.
    """
    model_config = ConfigDict(
        extra='forbid',
    )
    state: State3


class State4(StrEnum):
    working = 'working'


class Status2(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    state: State4


class State5(StrEnum):
    failing = 'failing'


class Status3(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    reason: str = Field(..., description='A plain sentence for the admin. Never holds a secret value.')
    state: State5


class State6(StrEnum):
    paused = 'paused'


class Status4(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    cause: PauseCause
    state: State6


class Status(RootModel[Status1 | Status2 | Status3 | Status4]):
    root: Status1 | Status2 | Status3 | Status4


class SuspensionRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    suspended: bool


class SuspensionState(BaseModel):
    """
    The pause that an admin controls. `instance_status` tells which pause holds.
    """
    model_config = ConfigDict(
        extra='forbid',
    )
    etag: str
    manual: bool
    pending: bool


class SyncFact(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    duration_ms: int | None = Field(None, description='Absent for a job still in flight, and for one the mover gave no usable\npair of stamps for. Never zero to mean absent.', ge=0)
    job_id: str = Field(..., description="The mover's own job identity.")
    records_reported: int | None = Field(None, description='What the mover states it moved. Absent where it reported no count at\nall, which is a different answer from a reported zero.', ge=0)
    started_at: str | None = Field(None, description='Absent for a job the mover had not started.')
    status: str = Field(..., description="The mover's own word for how the sync ended, or `unknown` where the\nrecorded word was outside its documented vocabulary.")


class AppliedSchedule(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str] = Field(..., description="The non-empty list recorded from the instance's `CronWorkflow`.", min_length=1)
    origin: ScheduleOrigin | None = None
    suspended: bool = Field(..., description='Whether the recorded `CronWorkflow` is suspended.')
    timezone: str | None = Field(None, description="Absent when the `CronWorkflow` uses the Argo controller's timezone.")


class CatalogField(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    credential_route: bool = Field(..., description='True when the field picks the host, port, transport security or account that a saved credential is used for. A change to the field needs every secret field again in the same change.')
    default: Any | None = None
    description: str | None = None
    format: str | None = Field(None, description='For an array, the format of each item.')
    items: ItemType | None = None
    key: str
    max_items: int | None = Field(None, ge=0)
    max_length: int | None = Field(None, ge=0)
    maximum: int | None = None
    min_items: int | None = Field(None, ge=0)
    min_length: int | None = Field(None, ge=0)
    minimum: int | None = None
    multiline: bool | None = Field(None, description='True when the value can be long. The form shows a box with many lines. For an array, each line is one item.')
    network: Network | None = None
    order: int | None = None
    pattern: str | None = Field(None, description='For an array, the pattern of each item.')
    required: bool
    secret: bool
    title: str | None = None
    type: FieldType


class ConnectionWait(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    ended_at: AwareDatetime | None = None
    holder_started_at: AwareDatetime | None = None
    kind: Literal['connection']
    started_at: AwareDatetime


class ConnectorCondition(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    connection: ConnectorConnection
    pause: PauseCause | None = None


class ConnectorInstance(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    actions: list[ConnectorAction] = Field(..., description='The actions that the service accepts now. Empty in the answer to a create or a change, and\nwhen the instance list finds no sync `CronWorkflow` for the instance.')
    bundled: list[str] = Field(..., description='The bundled connectors that come with this instance.')
    condition: ConnectorCondition
    connector: str
    created_at: str | None = None
    created_by: str | None = None
    display_name: str
    fields: dict[str, Any] = Field(..., description='The plain catalog fields with their values.')
    managed_by: ManagedBy
    read_only: bool = Field(..., description='True for an instance that only an operator can change.')
    revision: str | None = Field(None, description='The Secret `resourceVersion`, also sent as the `ETag`. Absent for an operator instance.')
    secret_fields: dict[str, SecretFieldState]
    source_id: str
    status: Status
    updated_at: str | None = None
    updated_by: str | None = None


class InheritedSchedule(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str]
    origin: ScheduleOrigin


class InstanceList(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    instances: list[ConnectorInstance]


class LiveSchedule(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str]
    observed_at: AwareDatetime
    origin: ScheduleOrigin | None = None
    suspended: bool
    suspension_etag: str | None = None
    timezone: str | None = None


class LockWait(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    ended_at: AwareDatetime | None = None
    holder: str | None = None
    kind: Literal['lock']
    started_at: AwareDatetime


class PlacementWait(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    blocked_by_sync: bool
    ended_at: AwareDatetime | None = None
    episode_started_at: AwareDatetime | None = None
    kind: Literal['placement']
    reason: str | None = None
    started_at: AwareDatetime
    withdrawn_job: str | None = None


class ResourceState(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    inherited: Resources | None = None
    live: Resources | None = None
    read_error: str | None = None
    requested: Resources
    status: ScheduleStatus | None = None


class RunStageWait(RootModel[ConnectionWait | LockWait | PlacementWait]):
    root: ConnectionWait | LockWait | PlacementWait = Field(..., discriminator='kind')


class ScheduleObservation(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    observed_at: AwareDatetime
    status: ScheduleStatus


class ScheduleResponse(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    actions: list[ConnectorAction] | None = Field(None, description='The actions that the service accepts now. Absent when the status cannot be read or the\ninstance list does not list the instance. Empty when the instance has no sync `CronWorkflow`.')
    connector: str
    inherited: InheritedSchedule | None = None
    instance_status: Status | None = None
    live: LiveSchedule | None = None
    next_reconcile_at: AwareDatetime | None = None
    pending_reason: PendingReason | None = None
    read_error: str | None = None
    reconcile_interval_secs: int | None = None
    requested: RequestedSchedule | None = None
    resources: ResourceState
    revision: int = Field(..., ge=0)
    source_id: str
    status: ScheduleStatus | None = None
    suspension: SuspensionState | None = None


class CatalogEntry(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    area: str
    bundled_connectors: list[BundledConnector]
    fields: list[CatalogField]
    name: str
    readme: str | None = None
    schedule: list[str]
    title: str
    ui_supported: bool


class ConnectorCatalog(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    connectors: list[CatalogEntry]


class HealthScheduleRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    crons: list[str]
    last_observation: ScheduleObservation | None = None
    read_error: str | None = None
    revision: int = Field(..., ge=0)


class RunStage(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    airbyte_job_id: str | None = None
    attempt: int = Field(..., ge=0)
    duration_ms: int | None = Field(None, ge=0)
    finished_at: AwareDatetime | None = None
    peak_query_memory_bytes: int | None = Field(None, ge=0)
    queued_at: AwareDatetime
    reason: str | None = None
    resources: Resources | None = None
    stage: str
    started_at: AwareDatetime | None = None
    status: str
    waits: list[RunStageWait]


class Run(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    duration_ms: int | None = Field(None, ge=0)
    execution_started_at: AwareDatetime
    finished_at: AwareDatetime | None = None
    load_ms: int | None = Field(None, ge=0)
    records_reported: int | None = Field(None, ge=0)
    stages: list[RunStage]
    started_at: AwareDatetime
    status: str
    sync_id: str
    transform_ms: int | None = Field(None, ge=0)
    wait_ms: int | None = Field(None, ge=0)


class SyncHistoryResponse(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    connector: str
    history_read_error: str | None = None
    runs: list[Run]
    source_id: str | None = Field(None, description='The installation the window was narrowed to, echoed back. Absent when\nthe window spans every instance of the connector in the tenant.')
    syncs: list[SyncFact] = Field(..., description='A bounded window, newest first — not the full retained history.')
    tenant_id: str = Field(..., description="The caller's tenant. The window holds only the syncs of this tenant.")
    window: int = Field(..., description='How many rows this window holds at most, so the page can say the list\nis a window rather than everything.', ge=0)


class ConnectorHealth(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    actions: list[ConnectorAction] | None = Field(None, description='The actions that the service accepts now. Absent when the status is absent. Empty when the\nconnector has no sync `CronWorkflow`.')
    condition: ConnectorCondition | None = None
    configured: bool = Field(..., description='The instance list holds the connector.')
    connector: str
    display_name: str | None = Field(None, description='The name of the instance in the instance list. A bundled connector has the name of its main\ninstance. Absent when the instance list does not hold the instance.')
    included_with: str | None = Field(None, description='The main connector that this connector comes with. The row of the main connector has the\nsame `source_id`. Absent for a connector that does not come with another one, and when the\ninstance list does not hold the instance.')
    last_successful_run: Run | None = None
    last_sync: SyncFact | None = None
    latest_run: Run | None = None
    read_only: bool | None = Field(None, description='True for an instance that only an operator can change. A bundled connector has the value of\nits main instance. Absent when the instance list does not hold the instance.')
    schedule: AppliedSchedule | None = None
    schedule_request: HealthScheduleRequest | None = None
    source_id: str | None = Field(None, description="The installation's own id within that tenant. Absent when the ledger row has no source id.")
    status: Status | None = None
    tenant_id: str = Field(..., description="The caller's tenant. The summary holds only the rows of this tenant.")
    title: str = Field(..., description='The catalog title of the connector. The connector key when the catalog does not hold it.')


class ConnectorHealthResponse(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    as_of: str = Field(..., description='When this answer was computed. Dates the answer; `checked_at` dates the\nfacts in it.')
    checked_at: str | None = Field(None, description='When the mover was last read. Absent before the first sweep sealed.')
    connectors: list[ConnectorHealth]
    history_available: bool = Field(..., description='False when nothing has been recorded at all, so the page can say so\ninstead of implying health.')
    history_read_error: str | None = None
    schedule_read_error: str | None = None
    sync_actions_available: bool
    typical_read_interval_ms: int | None = Field(None, description='The median gap between the recent sealed ticks. Measured, not\nconfigured — nothing on this path knows what cadence was intended.\nAbsent where too few ticks are recorded to establish one.', ge=0)
