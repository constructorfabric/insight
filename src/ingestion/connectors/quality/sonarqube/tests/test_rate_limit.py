import logging
from unittest.mock import Mock

import pytest
from conftest import URL
from jsonschema import ValidationError, validate
from requests_mock import Mocker
from source_sonarqube.api import Client
from source_sonarqube.source import SonarQube


def config_for(client: Client) -> dict[str, object]:
    return client.config.model_dump(exclude_none=True, mode="json") | {"sonarqube_token": "fixture"}


def test_limit_is_optional(client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch) -> None:
    config = config_for(client)
    schema = SonarQube().spec(logging.getLogger()).connectionSpecification
    validate(config, schema)
    validate(config | {"max_requests_per_second": "5"}, schema)
    assert "max_requests_per_second" in schema["properties"]
    sleep = Mock()
    monkeypatch.setattr("source_sonarqube.api.sleep", sleep)
    requests_mock.get(URL + "metrics/search", json={})
    client.get("metrics/search")
    client.get("metrics/search")
    sleep.assert_not_called()


@pytest.mark.parametrize("value", ["", "0", "-1", "1.5", "fast", True, 5, "1000000000"])
def test_bad_limit_fails_before_network(client: Client, value: object, requests_mock: Mocker) -> None:
    config = config_for(client) | {"max_requests_per_second": value}
    with pytest.raises(ValidationError):
        validate(config, SonarQube().spec(logging.getLogger()).connectionSpecification)
    ok, error = SonarQube().check_connection(logging.getLogger(), config)
    assert not ok and error and "max_requests_per_second" in error
    assert not requests_mock.called


def test_streams_and_retries_share_one_limit(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    now = 0.0
    waits = []

    def advance(seconds: float) -> None:
        nonlocal now
        waits.append(seconds)
        now += seconds

    monkeypatch.setattr("source_sonarqube.api.monotonic", lambda: now)
    monkeypatch.setattr("source_sonarqube.api.sleep", advance)
    streams = SonarQube().streams(config_for(client) | {"max_requests_per_second": "4"})
    requests_mock.get(URL + "components/search", json={})
    requests_mock.get(URL + "sources/lines", [{"status_code": 429, "headers": {"Retry-After": "0"}}, {"json": {}}])
    requests_mock.get(URL + "metrics/search", [{"status_code": 503, "headers": {"Retry-After": "2"}}, {"json": {}}])
    streams[0].client.get("components/search")
    assert not waits
    now += 0.1
    streams[1].client.get("sources/lines")
    assert now == pytest.approx(0.5)
    now += 5
    streams[2].client.get("metrics/search")
    assert now == pytest.approx(7.5)
    streams[0].client.get("components/search")
    assert now == pytest.approx(7.75)
    assert requests_mock.call_count == 6
