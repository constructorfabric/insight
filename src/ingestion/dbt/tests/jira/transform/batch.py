"""The session's declared scenarios: seeded together, built once."""

from __future__ import annotations

import warnings
from collections.abc import Callable
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import pytest
from helpers import SOURCE_ID

if TYPE_CHECKING:
    from conftest import Scenario, Warehouse

Rows = list[dict[str, Any]] | Callable[[], list[dict[str, Any]]]


@dataclass(frozen=True)
class Case:
    """The bronze one scenario is about, declared beside the test that reads it:
    the keyword arguments of `Scenario.seed`, each a list of rows or a function
    returning one when the rows depend on the time they are seeded at."""

    streams: dict[str, Rows]
    #: What the scenario needs built beyond its module's `SELECTOR`.
    selector: str | None = None


def case(*, fields: Rows, issues: Rows, selector: str | None = None, **streams: Rows) -> Any:
    """Declare a test's bronze so the session can seed and build it with every other.

    A build costs about fifteen seconds whatever it builds — nearly all of it
    ClickHouse analysing a query it then analyses again to insert — so the
    suite's runtime is the NUMBER of builds, not their content. A decorated
    test's rows go in with every other declared scenario's, under a source id of
    its own, and every scenario reads its own answer out of one build.

    A test that builds more than once uses `@phased`. A test that expects a
    build to fail, or rewrites bronze half way through, carries no decorator and
    gets an exclusive warehouse.
    """

    def declare(test: Any) -> Any:
        test.case = Case({"fields": fields, "issues": issues, **streams}, selector)
        return test

    return declare


def after_cases(test: Any) -> Any:
    """Run the test on the declared scenarios' worker, after all of them."""
    test.after_cases = True
    return test


#: What `Batch` has seeded and built: every declared scenario, or one module's.
ALL_MODULES = "*"


class Batch:
    """Every declared scenario of the session, seeded together and built once.

    The build selects the union of the modules' `SELECTOR`s. If it fails, each
    module's scenarios are built on their own instead, so the failure lands on
    the module whose bronze breaks the build and not on the whole suite.
    """

    def __init__(
        self,
        warehouse: Warehouse,
        items: list[pytest.Item],
        *,
        make_scenario: Callable[[str], Scenario],
        truncate: Callable[[], None],
        selector: str,
    ) -> None:
        self.warehouse = warehouse
        self._truncate = truncate
        self._cases: dict[tuple[str, str], Case] = {}
        self.scenarios: dict[tuple[str, str], Scenario] = {}
        self._selectors: dict[tuple[str, str], str] = {}
        for item in items:
            function = getattr(item, "function", None)
            if function is None or not hasattr(function, "case"):
                continue
            key = (item.module.__name__, function.__name__)
            if key in self._cases:
                continue
            module = item.module.__name__.removeprefix("test_")
            self._cases[key] = function.case
            self.scenarios[key] = make_scenario(f"{SOURCE_ID}-{module}-{function.__name__.removeprefix('test_')}")
            self._selectors[key] = " ".join(
                filter(None, (getattr(item.module, "SELECTOR", selector), function.case.selector))
            )
        self.built: str | None = None
        self.generation = -1
        self.failure: str | None = None
        self.module_failures: dict[str, BaseException] = {}

    def scenario(self, module: str, test: str) -> Scenario:
        """The scenario for one test, building the batch first if it must.

        A test with no `case` truncates bronze for itself, which takes the
        batch's rows with it — so the generation is checked rather than assumed,
        and the batch is rebuilt if an exclusive test ran since.
        """
        if module in self.module_failures:
            raise self.module_failures[module]
        current = self.generation == self.warehouse.generation
        if not (current and self.built in {ALL_MODULES, module}):
            if self.failure is None:
                self._build_shared()
            if self.failure is not None:
                try:
                    self._build(module)
                except (Exception, pytest.fail.Exception) as error:
                    self.module_failures[module] = error
                    raise
        return self.scenarios[(module, test)]

    def shared_build_failure(self) -> str | None:
        """Why the build of every declared scenario failed, trying it if no scenario has."""
        if self._cases and self.failure is None and self.built != ALL_MODULES:
            self._build_shared()
        return self.failure

    def _build_shared(self) -> None:
        try:
            self._build(ALL_MODULES)
        except (Exception, pytest.fail.Exception) as error:  # noqa: BLE001 - a seed or build error moves to module builds
            self.failure = str(error)
            warnings.warn(
                pytest.PytestWarning(f"The shared build failed; building module by module:\n{error}"), stacklevel=1
            )

    def _build(self, scope: str) -> None:
        self._truncate()
        self.built = None
        keys = [key for key in self._cases if scope in {ALL_MODULES, key[0]}]
        for key in keys:
            streams = self._cases[key].streams
            self.scenarios[key].seed(**{name: rows() if callable(rows) else rows for name, rows in streams.items()})
        selectors = (selector for key, selector in self._selectors.items() if scope in {ALL_MODULES, key[0]})
        self.warehouse.build(" ".join(dict.fromkeys(token for selector in selectors for token in selector.split())))
        self.built = scope
        self.generation = self.warehouse.generation
