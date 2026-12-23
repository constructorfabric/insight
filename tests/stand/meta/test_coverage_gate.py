"""Meta-tests for the coverage gate — no stand, no network.

A gate that prints a blocking violation while exiting 0 is worse than no gate:
it converts a real gap into a green run plus a wall of text nobody reads. These
pin the mechanics that could do that — the verdict, the exit code and the
rendered report all deriving from one predicate — and the two failure modes this
gate exists for.

These pin the gate this suite runs on itself. `scripts/ci/api_coverage.py` gates the
authenticator's own suite the same way, over its own tables.

"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from insight_stand import coverage

METRICS = coverage.Operation(method="GET", path="/api/analytics/v1/metrics")
SUBCHART = coverage.Operation(method="GET", path="/api/identity/v1/subchart")
CATALOGUE = [METRICS, SUBCHART]


def _ledger(rows: dict[tuple[str, str], list[int]]) -> list[dict[str, Any]]:
    return [
        {"method": method, "path": path, "statuses": statuses}
        for (method, path), statuses in rows.items()
    ]


def _spec(paths: dict[str, dict[str, list[int]]]) -> dict[str, Any]:
    return {
        "paths": {
            path: {
                method: {"responses": {str(code): {} for code in codes}}
                for method, codes in methods.items()
            }
            for path, methods in paths.items()
        }
    }


def _passing_catalogue() -> coverage.CatalogueReport:
    """A catalogue with nothing to report, so a spec finding stands alone."""
    return _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200],
            (SUBCHART.method, SUBCHART.path): [200],
        }
    )


def _catalogue_report(rows: dict[tuple[str, str], list[int]]) -> coverage.CatalogueReport:
    return coverage.CatalogueReport(catalogue=CATALOGUE, observed=coverage.by_label(_ledger(rows)))


def test_an_operation_only_the_sweep_touched_is_not_covered() -> None:
    """The failure this gate exists for.

    `api/test_gateway.py` calls every catalogued operation anonymously, so every
    one appears in the ledger whether or not a test ever used it. Treating
    presence as coverage would report 100% for a suite that asserts nothing but
    the edge's refusal — which is exactly the shape a naive port of the rig's
    gate would have had.
    """
    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200, 401],
            (SUBCHART.method, SUBCHART.path): [401],
        }
    )

    assert report.exercised == [METRICS.label]
    assert report.swept_only == [SUBCHART.label]
    assert not report.passed

    violations = coverage.violations(report, None)
    assert any("SWEPT ONLY" in v and SUBCHART.path in v for v in violations), violations


def test_an_operation_only_the_admin_sweep_touched_is_not_covered() -> None:
    """The same failure as the anonymous sweep, one status code over.

    `identity/test_admin.py` calls every admin-gated operation without the
    grant, so every one of them carries a 403 whether or not a test ever drove
    it. Counting that as coverage would hide precisely the operations nobody
    exercised — and unlike the 401 case, the observation comes from a suite that
    looks like it is testing the route.
    """
    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200],
            (SUBCHART.method, SUBCHART.path): [401, 403],
        }
    )

    assert report.exercised == [METRICS.label]
    assert report.swept_only == [SUBCHART.label]
    assert not report.passed


def test_a_refusal_beside_a_real_answer_still_counts_as_covered() -> None:
    """The guard must not punish a route for also being tested for refusal."""
    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200, 401, 403],
            (SUBCHART.method, SUBCHART.path): [200],
        }
    )

    assert sorted(report.exercised) == sorted([METRICS.label, SUBCHART.label])
    assert report.passed


@pytest.mark.parametrize("earned", [404, 400])
def test_a_refusal_no_sweep_produces_is_not_in_the_set(earned: int) -> None:
    """The boundary, named by the operations that sit on it.

    `REFUSALS` is not "statuses that are refusals" — it is "statuses a sweep
    stamps on every operation it touches". 404 and 400 are earned per route, and
    the suite exercises `POST /v1/resolution/detach` only at 404 and
    `POST /v1/resolution/merge` only at 400, both deliberately. Widening the set
    by the loose reading would report those as gaps and block the merge queue.
    """
    assert earned not in coverage.REFUSALS

    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [earned],
            (SUBCHART.method, SUBCHART.path): [200],
        }
    )

    assert METRICS.label in report.exercised
    assert report.passed


def test_a_bare_403_with_no_anonymous_call_is_still_only_a_sweep() -> None:
    """An operation the admin sweep touched and the anonymous sweep somehow did
    not is in the same position: refused, never answered."""
    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [403],
            (SUBCHART.method, SUBCHART.path): [200],
        }
    )

    assert report.swept_only == [METRICS.label]
    assert not report.passed


def test_a_real_id_counts_against_the_operation_it_belongs_to() -> None:
    """A concrete url folds onto its catalogued template — see `fold_onto_catalogue`."""
    catalogued = coverage.Operation(
        method="PUT",
        path="/api/analytics/v1/metrics/example.absent_metric",
        template="/api/analytics/v1/metrics/{metric_key}",
    )
    report = coverage.CatalogueReport(
        catalogue=[catalogued],
        observed=coverage.by_label(
            _ledger(
                {
                    ("PUT", catalogued.path): [401],  # the sweep
                    ("PUT", "/api/analytics/v1/metrics/scratch.key"): [200],
                }
            )
        ),
    )

    assert report.exercised == [catalogued.key]
    assert not report.swept_only
    assert report.passed


def test_a_catalogue_entry_without_a_template_still_matches_itself() -> None:
    """A ledger from a suite that predates templates must not crash the gate."""
    report = _catalogue_report({(METRICS.method, METRICS.path): [200]})
    assert METRICS.key == METRICS.label
    assert report.exercised == [METRICS.label]


def test_a_catalogued_operation_nobody_called_fails() -> None:
    """`operations.py` naming a route no test reaches is a gate failure.

    Distinct from swept-only: this one is absent from the ledger entirely, which
    means even the 401 sweep did not reach it — usually a typo'd path, which
    would otherwise sit in the catalogue looking like coverage forever.
    """
    report = _catalogue_report({(METRICS.method, METRICS.path): [200]})

    assert report.unobserved == [SUBCHART.label]
    assert not report.passed
    assert any("NEVER CALLED" in v for v in coverage.violations(report, None))


def test_a_fully_exercised_catalogue_passes() -> None:
    report = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200, 401],
            (SUBCHART.method, SUBCHART.path): [200, 401],
        }
    )
    assert report.passed
    assert not coverage.violations(report, None)


def test_the_verdict_and_the_violations_cannot_disagree() -> None:
    """PASS is `no violations`, not a second opinion about them."""
    failing = _catalogue_report({(SUBCHART.method, SUBCHART.path): [401]})
    rendered = coverage.render(failing, None)
    assert "❌ FAIL" in rendered and "✅ PASS" not in rendered
    assert coverage.violations(failing, None)

    passing = _catalogue_report(
        {
            (METRICS.method, METRICS.path): [200],
            (SUBCHART.method, SUBCHART.path): [200],
        }
    )
    assert "✅ PASS" in coverage.render(passing, None)


def test_gateway_prefixes_fold_onto_the_service_contract() -> None:
    """`/api/analytics/v1/metrics` is the document's `/v1/metrics`.

    The gateway strips the prefix before the service sees the request
    (`routes.yaml`, `strip_prefix: true`), so the ledger's gateway paths and the
    spec's service paths describe the same call. Getting this wrong would report
    every operation as unmatched — a 0% that looks like a broken suite rather
    than a broken matcher.
    """
    spec_ops = coverage.spec_operations(_spec({"/v1/metrics": {"get": [200, 404]}}))
    validated, unmatched = coverage.match_against_spec(
        _ledger({("GET", "/api/analytics/v1/metrics"): [200]}),
        "/api/analytics",
        spec_ops,
    )

    assert validated == {"GET /v1/metrics": {200}}
    assert not unmatched


def test_a_path_parameter_matches_its_template() -> None:
    spec_ops = coverage.spec_operations(_spec({"/v1/metrics/{metric_key}": {"get": [200]}}))
    validated, _ = coverage.match_against_spec(
        _ledger({("GET", "/api/analytics/v1/metrics/abc.key"): [200]}),
        "/api/analytics",
        spec_ops,
    )
    assert validated == {"GET /v1/metrics/{metric_key}": {200}}


def test_a_literal_path_wins_over_a_same_arity_template() -> None:
    """`/v1/metrics/export` is not a custom metric whose key is "export".

    Both templates have two segments, so ordering decides. Sorting by
    `{param}` count is what makes the answer independent of the order the
    document happened to list them in.
    """
    spec_ops = coverage.spec_operations(
        _spec({"/v1/metrics/{metric_key}": {"get": [200]}, "/v1/metrics/export": {"get": [200]}})
    )
    validated, _ = coverage.match_against_spec(
        _ledger({("GET", "/api/analytics/v1/metrics/export"): [200]}),
        "/api/analytics",
        spec_ops,
    )
    assert validated == {"GET /v1/metrics/export": {200}}


def test_401_and_403_are_required_where_a_handler_can_answer_them() -> None:
    """The authorization codes stay required, pinned — on a route that has them.

    `POST /v1/metric-results` is the one analytics operation whose 403 comes
    from a visibility check rather than a role stub, so it is deliberately NOT
    in BLOCKED. in BLOCKED.
    """
    op = "POST /v1/metric-results"
    spec_ops = coverage.spec_operations(
        _spec({"/v1/metric-results": {"post": [200, 401, 403, 429, 500]}})
    )
    report = coverage.SpecReport(spec_ops=spec_ops, validated={op: {200}}, unmatched=[])

    required = report.required[op]
    assert 401 in required and 403 in required
    assert 429 not in required, "no rate limiter fronts this stand"
    assert 500 not in required, "a server fault is not deterministically inducible"
    assert report.uncovered[op] == {401, 403}


def test_403_is_subtracted_only_where_no_handler_can_produce_it() -> None:
    """403 stays a per-route judgement, never universal.

    `.standard_errors` stamps 403 on nearly every analytics route (#1669), so
    requiring it everywhere would demand a response the service has no code to
    send. Which routes can actually refuse, and why, is sourced at
    `_NO_AUTHORIZATION_PATH` in `coverage.py`.
    """
    assert 403 not in coverage.UNIVERSAL_BOILERPLATE, "must stay a per-route judgement"
    assert 403 in coverage.BLOCKED["POST /v1/metric-drilldown/export"], "no gate on the export"
    assert "POST /v1/metric-results" not in coverage.BLOCKED

    spec_ops = coverage.spec_operations(
        _spec({"/v1/metric-drilldown/export": {"post": [200, 401, 403, 404]}})
    )
    report = coverage.SpecReport(
        spec_ops=spec_ops, validated={"POST /v1/metric-drilldown/export": {200}}, unmatched=[]
    )
    assert report.required["POST /v1/metric-drilldown/export"] == {200, 401, 404}, (
        "403 subtracted; a code this list says nothing about is untouched"
    )


def test_an_exclusion_the_document_outgrew_is_reported() -> None:
    """The staleness an operation-level check cannot see.

    A #1669 fidelity fix does not remove the operation — it stops the operation
    over-declaring. An exclusion written against the old text then suppresses
    nothing while still reading as a live judgement about the route, which is
    the worst state for a suppression list to be in. Two entries here reached
    it the moment #2134 landed.
    """
    op = next(iter(coverage.BLOCKED))
    corrected = {op.split(" ", 1)[1]: {op.split(" ", 1)[0].lower(): [200, 401]}}
    report = coverage.SpecReport(
        spec_ops=coverage.spec_operations(_spec(corrected)), validated={op: {200}}, unmatched=[]
    )

    assert report.blocked_undeclared == {op: set(coverage.BLOCKED[op])}
    assert any(
        "stale BLOCKED" in note and "declares" in note for note in coverage.advisories(report)
    )
    assert not any(
        "stale BLOCKED" in v for v in coverage.violations(_passing_catalogue(), report)
    ), "hygiene is reported, never blocking — a corrected document must not fail the gate"


def test_409_is_subtracted_everywhere_a_route_cannot_conflict() -> None:
    """The second sourced exclusion, kept off the routes that really can conflict.

    `already_exists`, `aborted` and `conflict` appear on no read-only,
    drilldown-export or custom-metric route but create and replace, so 409
    there is boilerplate the spec declares and no handler can send. Create (a
    duplicate `metric_key`) and replace (a `source_key` of another metric)
    have a real 409, covered by tests rather than blocked, so neither has an
    entry. Every route that does have one subtracts 409.
    """
    non_conflicting = {op for op, codes in coverage.BLOCKED.items() if 409 not in codes}
    assert non_conflicting == set(), "every excluded route subtracts 409"
    conflict_capable = {"POST /v1/metrics", "PUT /v1/metrics/{metric_key}"}
    assert not conflict_capable & coverage.BLOCKED.keys(), (
        "a route with a real 409 must be proved by a test, not blocked"
    )
    assert "POST /v1/metric-results" not in coverage.BLOCKED, (
        "#2134 already removed 409 from its declaration; an entry here would be stale"
    )


def test_an_undeclared_code_the_suite_proved_is_reported() -> None:
    """The under-declaration half of #1669.

    A code the route answers but the document omits has no column in the
    matrix, so without this it would be invisible — the suite covers it, the
    contract does not describe it, and only one of those is a problem.
    """
    spec_ops = coverage.spec_operations(_spec({"/v1/metrics": {"get": [200]}}))
    report = coverage.SpecReport(
        spec_ops=spec_ops, validated={"GET /v1/metrics": {200, 415}}, unmatched=[]
    )

    assert report.undeclared == {"GET /v1/metrics": {415}}
    assert any("observed but undeclared" in note for note in coverage.advisories(report))


def test_the_session_ledger_survives_these_tests() -> None:
    """The hazard `meta/conftest.py` exists for, pinned from inside it."""
    coverage.record("GET", "/api/analytics/v1/from-an-earlier-test", 200)

    with coverage.isolated():
        coverage.reset()
        coverage.record("GET", "/api/analytics/v1/only-inside", 500)
        assert coverage.by_label(coverage.observed_rows()) == {
            "GET /api/analytics/v1/only-inside": {500}
        }

    surviving = coverage.by_label(coverage.observed_rows())
    assert surviving["GET /api/analytics/v1/from-an-earlier-test"] == {200}
    assert "GET /api/analytics/v1/only-inside" not in surviving


def test_the_ledger_merges_rather_than_overwrites(tmp_path: Any) -> None:
    """Two partial runs against one stand add up — see `dump()`."""
    target = tmp_path / "ledger.json"

    coverage.reset()
    coverage.record("GET", "/api/analytics/v1/metrics", 200)
    coverage.dump(target)

    coverage.reset()
    coverage.record("GET", "/api/analytics/v1/metrics", 404)
    coverage.record("GET", "/api/identity/v1/subchart", 200)
    coverage.dump(target)
    coverage.reset()

    merged = coverage.by_label(coverage.load_ledger(target))
    assert merged["GET /api/analytics/v1/metrics"] == {200, 404}
    assert merged["GET /api/identity/v1/subchart"] == {200}


@pytest.mark.parametrize("prefix", ["/api/analytics", "/api/connectors"])
@pytest.mark.parametrize("observed", [False, True])
def test_each_service_contract_requires_its_own_observations(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], prefix: str, observed: bool
) -> None:
    analytics = tmp_path / "analytics.json"
    analytics.write_text(json.dumps(_spec({"/v1/metrics": {"get": [200]}})))
    connectors = tmp_path / "connectors.json"
    connectors.write_text(json.dumps(_spec({"/v1/connector-health": {"get": [200]}})))
    catalogue = tmp_path / "catalogue.json"
    catalogue.write_text("[]")
    rows = _ledger({("GET", "/api/analytics/v1/metrics"): [200]})
    if observed:
        rows += _ledger({("GET", f"{prefix}/v1/connector-health"): [200]})
    ledger = tmp_path / "observed.json"
    ledger.write_text(json.dumps(rows))

    status = coverage.main(
        [
            "--observed",
            str(ledger),
            "--catalogue",
            str(catalogue),
            "--spec",
            f"/api/analytics={analytics}",
            "--spec",
            f"/api/connectors={connectors}",
        ]
    )

    covered = observed and prefix == "/api/connectors"
    assert status == (0 if covered else 1)
    assert ("MISSING: GET /v1/connector-health" in capsys.readouterr().out) == (not covered)


def _gate_arguments(tmp_path: Path, rows: list[dict[str, Any]]) -> list[str]:
    ledger = tmp_path / "observed.json"
    ledger.write_text(json.dumps(rows))
    catalogue = tmp_path / "catalogue.json"
    catalogue.write_text("[]")
    return ["--observed", str(ledger), "--catalogue", str(catalogue)]


def test_each_document_matches_observations_at_its_own_prefix(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    first = tmp_path / "first.json"
    first.write_text(json.dumps(_spec({"/v1/first": {"get": [200]}})))
    second = tmp_path / "second.json"
    second.write_text(json.dumps(_spec({"/v1/second": {"get": [200]}})))
    args = _gate_arguments(
        tmp_path,
        _ledger({("GET", "/api/first/v1/first"): [200], ("GET", "/api/second/v1/second"): [200]}),
    )

    status = coverage.main(
        [*args, "--spec", f"/api/first={first}", "--spec", f"/api/second={second}"]
    )

    assert status == 0
    assert (
        "OpenAPI contracts: **100.0%** of coverable status codes (2/2)." in capsys.readouterr().out
    )


@pytest.mark.parametrize("value", ["{path}", "={path}", "/api/example=", "api/example={path}", ""])
def test_malformed_spec_values_are_usage_errors(tmp_path: Path, value: str) -> None:
    spec = tmp_path / "spec.json"
    spec.write_text(json.dumps(_spec({})))
    args = _gate_arguments(tmp_path, [])
    value = value.format(path=spec)

    with pytest.raises(SystemExit) as error:
        coverage.main([*args, "--spec", value])

    assert error.value.code == 2, f"should reject: {value!r}"


def test_repeated_spec_prefixes_are_usage_errors(tmp_path: Path) -> None:
    first = tmp_path / "first.json"
    first.write_text(json.dumps(_spec({})))
    second = tmp_path / "second.json"
    second.write_text(json.dumps(_spec({})))
    args = _gate_arguments(tmp_path, [])

    with pytest.raises(SystemExit) as error:
        coverage.main(
            [*args, "--spec", f"/api/example={first}", "--spec", f"/api/example={second}"]
        )

    assert error.value.code == 2


@pytest.mark.parametrize("observed_prefix", ["/api/first", "/api/second"])
def test_operation_keys_shared_by_documents_are_usage_errors(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], observed_prefix: str
) -> None:
    first = tmp_path / "first.json"
    first.write_text(json.dumps(_spec({"/v1/shared": {"get": [200]}})))
    second = tmp_path / "second.json"
    second.write_text(json.dumps(_spec({"/v1/shared": {"get": [200]}})))
    args = _gate_arguments(tmp_path, _ledger({("GET", f"{observed_prefix}/v1/shared"): [200]}))

    with pytest.raises(SystemExit) as error:
        coverage.main([*args, "--spec", f"/api/first={first}", "--spec", f"/api/second={second}"])

    assert error.value.code == 2, f"should reject shared operation observed at {observed_prefix}"
    diagnostic = capsys.readouterr().err
    assert "GET /v1/shared" in diagnostic
    assert "/api/first" in diagnostic
    assert "/api/second" in diagnostic


def test_missing_spec_files_are_usage_errors(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    spec = tmp_path / "missing.json"
    args = _gate_arguments(tmp_path, [])

    with pytest.raises(SystemExit) as error:
        coverage.main([*args, "--spec", f"/api/example={spec}"])

    assert error.value.code == 2
    diagnostic = capsys.readouterr().err
    assert str(spec) in diagnostic
    assert "Traceback" not in diagnostic
