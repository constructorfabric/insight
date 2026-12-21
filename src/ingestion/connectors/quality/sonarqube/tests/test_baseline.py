import pytest
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, Page, ReadError
from source_sonarqube.projects import search
from source_sonarqube.records import Scope


def page(index: int, total: int, *keys: str) -> Object:
    data = Page(p=index, ps=2, total=total).model_dump(exclude_none=True)
    return data | {"issues": [{"key": k} for k in keys]}


def test_insert_before_second_page_does_not_hide_the_oldest_issue(client: Client, requests_mock: Mocker) -> None:
    path = URL + "issues/search"
    requests_mock.get(path + "?p=1", [{"json": page(1, 4, "a", "b")}, {"json": page(1, 5, "new", "a")}])
    requests_mock.get(path + "?p=2", json=page(2, 5, "b", "c"))
    requests_mock.get(path + "?p=3", json=page(3, 5, "old"))
    keys = [item["key"] for item in search(Scope(client, "p"), "issues")]
    assert all(r.qs["asc"] == ["true"] for r in requests_mock.request_history)
    assert sorted(keys) == ["a", "b", "c", "new", "old"]


def test_repeated_shift_cannot_complete_a_baseline(client: Client, requests_mock: Mocker) -> None:
    path = URL + "issues/search"
    requests_mock.get(path + "?p=1", json=page(1, 4, "a", "b"))
    requests_mock.get(path + "?p=2", json=page(2, 4, "b", "c"))
    with pytest.raises(ReadError, match="Incomplete"):
        list(search(Scope(client, "p"), "issues"))
    assert requests_mock.call_count == 6


def test_shifted_large_index_restarts_without_repeating_details(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr("source_sonarqube.projects.SEARCH_LIMIT", 1)
    path = URL + "issues/search"
    requests_mock.get(path, json=page(1, 2, "a", "b"))
    requests_mock.get(URL + "issues/list", [{"json": page(1, 2, "a", "a")}, {"json": page(1, 2, "a", "b")}])
    requests_mock.get(path + "?issues=a", json=page(1, 1, "a"))
    assert [item["key"] for item in search(Scope(client, "p"), "issues")] == ["a", "b"]
    assert sum(r.path.endswith("issues/list") for r in requests_mock.request_history) == 2
