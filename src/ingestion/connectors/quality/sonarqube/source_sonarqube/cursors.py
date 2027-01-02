import hashlib
import json
from datetime import UTC, datetime, timedelta

from pydantic import AwareDatetime, BaseModel, TypeAdapter

from source_sonarqube.api import Object, Params, ReadError, key

OVERLAP = timedelta(hours=1)


def timestamp(value: str) -> datetime:
    try:
        date = datetime.fromisoformat(value)
    except ValueError:
        raise ReadError("Invalid SonarQube timestamp") from None
    return date.replace(tzinfo=UTC) if date.tzinfo is None else date.astimezone(UTC)


def since(date: datetime | None, field: str = "from") -> Params:
    return {field: date.strftime("%Y-%m-%dT%H:%M:%S%z")} if date else {}


def digest(item: Object) -> str:
    return hashlib.sha256(json.dumps(item, sort_keys=True).encode()).hexdigest()


class Boundary(BaseModel, frozen=True):
    date: AwareDatetime | None = None
    ids: frozenset[str] = frozenset()

    def contains(self, date: datetime, identifier: str) -> bool:
        return self.date is not None and (date < self.date or date == self.date and identifier in self.ids)

    def advance(self, date: datetime, identifier: str) -> "Boundary":
        if self.date and date < self.date:
            return self
        ids = self.ids if self.date == date else frozenset()
        return Boundary(date=date, ids=ids | {identifier})


class DetailRetry(BaseModel, frozen=True):
    count: int
    retry_at: AwareDatetime | None = None


class Cursor(BaseModel, frozen=True):
    searched: AwareDatetime | None = None
    pending_details: dict[str, DetailRetry] = {}
    started: AwareDatetime | None = None
    recent: dict[str, str] = {}
    analyses: Boundary = Boundary()
    history: AwareDatetime | None = None
    pull_date: AwareDatetime | None = None
    pending_floor: AwareDatetime | None = None
    inventory: str = ""

    @property
    def floor(self) -> datetime | None:
        start = self.searched or self.started
        return start - OVERLAP if start else None


class Failure(BaseModel, frozen=True):
    count: int
    reason: str
    retry_at: AwareDatetime | None = None


class Project(BaseModel, frozen=True):
    scopes: dict[str, Cursor] = {}
    tasks: Boundary = Boundary()
    recent_tasks: dict[str, AwareDatetime] = {}
    failures: dict[str, Failure] = {}
    queue: str = ""
    task_access: int | None = None


type Projects = dict[str, Project]
PROJECTS = TypeAdapter(Projects)


def finding_time(item: Object) -> datetime:
    return timestamp(key(item, "updateDate"))
