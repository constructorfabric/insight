from pathlib import Path

import pytest
from pydantic import TypeAdapter
from requests_mock import Mocker
from source_sonarqube.api import Client, Config, Object

URL = "https://sonar.example.test/base/api/"
TENANT = "10000000-0000-4000-8000-000000000001"


@pytest.fixture
def client() -> Client:
    return Client(
        Config.model_validate(
            {
                "insight_tenant_id": TENANT,
                "insight_source_id": "source",
                "sonarqube_url": URL[:-5],
                "sonarqube_token": "example",
            }
        )
    )


@pytest.fixture
def api(requests_mock: Mocker) -> dict[str, Object]:
    data = TypeAdapter(dict[str, Object]).validate_json(
        Path(__file__).with_name("fixtures").joinpath("responses.json").read_bytes()
    )
    for path, body in data.items():
        requests_mock.get(URL + path, json=body, headers={"Date": "Fri, 03 Jan 2025 12:00:00 GMT"})
    requests_mock.get(URL + "rules/search?activation=true", json=data["rules/active"])
    requests_mock.get(
        URL + "measures/component?component=file&metricKeys=quality_profiles",
        json={"component": {"key": "file", "measures": []}},
    )
    requests_mock.get(URL + "sources/lines?from=3", json=data["sources/lines-next"])
    requests_mock.get(URL + "sources/scm?from=3", json=data["sources/scm-next"])
    return data
