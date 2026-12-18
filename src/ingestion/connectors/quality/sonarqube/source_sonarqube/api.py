from collections.abc import Iterator
from datetime import UTC, datetime
from email.utils import parsedate_to_datetime
from time import monotonic, sleep
from typing import Annotated
from uuid import UUID

import requests
from pydantic import (
    BaseModel,
    ConfigDict,
    Field,
    HttpUrl,
    JsonValue,
    SecretStr,
    TypeAdapter,
    ValidationError,
    field_validator,
)
from pydantic.json_schema import JsonSchemaValue

type Object = dict[str, JsonValue]
type Params = dict[str, str | int]
type Identifier = Annotated[str, Field(min_length=1)]
OBJECT = TypeAdapter(Object)
ROWS = TypeAdapter(list[Object])
KEY = TypeAdapter(Identifier)
MAX_BYTES = 32 * 1024 * 1024


class ReadError(RuntimeError):
    file_key: str | None = None


class RetriesExhausted(ReadError):
    pass


class Unauthorized(ReadError):
    pass


class Unavailable(ReadError):
    def __init__(self, path: str, status: int) -> None:
        self.path = path
        self.status = status
        super().__init__(f"SonarQube {path} returned HTTP {status}")


def invalid(error: ValidationError, schema: JsonSchemaValue | None = None) -> ReadError:
    first = error.errors(include_input=False, include_context=False)[0]
    node = schema or {}
    definitions = node.get("$defs", {})
    fields = []
    for part in first["loc"]:
        if "$ref" in node:
            node = definitions[node["$ref"].split("/")[-1]]
        if part in node.get("properties", {}):
            fields.append(part)
            node = node["properties"][part]
        elif node.get("type") == "array":
            node = node.get("items", {})
        elif isinstance(node.get("additionalProperties"), dict):
            node = node["additionalProperties"]
        else:
            break
    return ReadError(f"Invalid SonarQube field {tuple(fields)}: {first['type']}")


def parse[T](adapter: TypeAdapter[T], data: object) -> T:
    try:
        return adapter.validate_python(data)
    except ValidationError as exc:
        raise invalid(exc, adapter.json_schema()) from None


class Config(BaseModel, frozen=True):
    insight_tenant_id: Identifier
    insight_source_id: Identifier
    sonarqube_url: HttpUrl
    sonarqube_token: SecretStr = Field(min_length=1)
    max_requests_per_second: str | None = Field(default=None, pattern=r"^[1-9][0-9]{0,8}$")

    @field_validator("insight_tenant_id")
    @classmethod
    def tenant(cls, value: str) -> str:
        tenant = UUID(value)
        if not tenant.int:
            raise ValueError("A tenant UUID cannot be nil")
        return str(tenant)

    @field_validator("sonarqube_url")
    @classmethod
    def server(cls, url: HttpUrl) -> HttpUrl:
        if url.scheme != "https" and url.host != "127.0.0.1":
            raise ValueError("Use HTTPS")
        if url.username or url.password or url.query or url.fragment:
            raise ValueError("Use a server URL without credentials, query or fragment")
        return url


class Paging(BaseModel, frozen=True):
    total: int = Field(ge=0)
    pageIndex: int = Field(ge=1)
    pageSize: int = Field(gt=0)


class Page(BaseModel):
    model_config = ConfigDict(frozen=True)
    paging: Paging | None = None
    total: int | None = Field(default=None, ge=0)
    p: int | None = None
    ps: int | None = None


PAGE = TypeAdapter(Page)


def key(row: Object, field: str = "key") -> str:
    return parse(KEY, row.get(field))


def rows(row: Object, field: str) -> list[Object]:
    return parse(ROWS, row.get(field))


class Client:
    def __init__(self, config: Config) -> None:
        self.config = config
        self.server_date: datetime | None = None
        self.url = str(config.sonarqube_url).rstrip("/") + "/api/"
        self.session = requests.Session()
        self.session.headers["Authorization"] = "Bearer " + config.sonarqube_token.get_secret_value()
        limit = config.max_requests_per_second
        self._interval = 1 / int(limit) if limit is not None else 0.0
        self._next_request = 0.0

    def _pace(self) -> None:
        if not self._interval:
            return
        remaining = self._next_request - monotonic()
        if remaining > 0:
            sleep(remaining)
        self._next_request = monotonic() + self._interval

    def get(self, path: str, **params: str | int) -> Object:
        for attempt in range(3):
            self._pace()
            try:
                with self.session.get(
                    self.url + path, params=params, timeout=(5, 30), allow_redirects=False, stream=True
                ) as response:
                    status = response.status_code
                    if status == 200:
                        if self.server_date is None and (header := response.headers.get("Date")):
                            try:
                                self.server_date = parsedate_to_datetime(header).astimezone(UTC)
                            except (ValueError, OverflowError):
                                raise ReadError("Invalid SonarQube server date") from None
                        return self.decode(response)
                    if status == 401:
                        raise Unauthorized(f"SonarQube {path} returned HTTP 401")
                    if status in {403, 404}:
                        raise Unavailable(path, status)
                    if status not in {429, 500, 502, 503, 504}:
                        raise ReadError(f"SonarQube {path} returned HTTP {status}")
                    delay = response.headers.get("Retry-After", "")
            except requests.RequestException:
                delay = ""
            if attempt < 2:
                sleep(min(int(delay), 30) if delay.isdecimal() and len(delay) < 6 else 2**attempt)
        raise RetriesExhausted(f"SonarQube {path} exhausted its retries")

    @staticmethod
    def decode(response: requests.Response) -> Object:
        data = bytearray()
        for chunk in response.iter_content(65536):
            if len(data) + len(chunk) > MAX_BYTES:
                raise ReadError("SonarQube response exceeds the page limit")
            data.extend(chunk)
        try:
            return OBJECT.validate_json(data)
        except ValidationError as exc:
            raise invalid(exc) from None

    def pages(self, path: str, *, tolerate_shift: bool = False, **params: str | int) -> Iterator[Object]:
        def read(index: int) -> tuple[Object, int, int]:
            data = self.get(path, **params, p=index, ps=100)
            page = parse(PAGE, data)
            count, number, size = (
                (page.total, page.p, page.ps)
                if page.paging is None
                else (page.paging.total, page.paging.pageIndex, page.paging.pageSize)
            )
            if count is None or number != index or size is None or size < 1:
                raise ReadError(f"Invalid pagination for {path}")
            return data, count, size

        first, total, page_size = read(1)
        if path == "components/search" and total > 10_000:
            raise ReadError("SonarQube components/search exceeds the 10,000 project limit")
        yield first
        page_count = (total + page_size - 1) // page_size
        for index in range(2, page_count + 1):
            data, count, size = read(index)
            if count != total and not tolerate_shift:
                raise ReadError(f"Result count changed for {path}")
            if size != page_size:
                raise ReadError(f"Page size changed for {path}")
            yield data

    def items(self, path: str, field: str, **params: str | int) -> Iterator[Object]:
        seen = 0
        for page in self.pages(path, **params):
            batch = rows(page, field)
            seen += len(batch)
            yield from batch
            paging = parse(PAGE, page)
            total = paging.paging.total if paging.paging else paging.total
        if seen != total:
            raise ReadError(f"Incomplete results for {path}")

    def components(self, path: str, **params: str | int) -> Iterator[Object]:
        seen: set[str] = set()
        for component in self.items(path, "components", **params):
            identifier = key(component)
            if identifier in seen:
                raise ReadError(f"Duplicate component in {path}")
            seen.add(identifier)
            yield component
