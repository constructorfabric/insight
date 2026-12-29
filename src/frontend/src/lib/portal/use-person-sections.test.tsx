// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { MetricResult } from "@/api/metric-results-client";
import { GROUPS } from "@/lib/insight/groups";
import { normalizeMetricResults } from "@/lib/metrics/collection";

const mocks = vi.hoisted(() => ({
  definitions: [] as unknown[],
  definitionsPending: false,
  byKey: new Map<string, unknown>(),
  isPending: false,
  cohort: [] as string[],
  item: null as string | null,
  setCalls: [] as Array<{
    entity: { type: string; ids?: string[] };
    range: { from: string; to: string };
    compareTo?: { from: string; to: string };
  }>,
}));

vi.mock("@/queries/metric-definitions", () => ({
  useMetricDefinitionsResponse: () => ({
    data: { metrics: mocks.definitions },
    isPending: mocks.definitionsPending,
  }),
}));
vi.mock("@/lib/portal/use-nav-location", () => ({
  useNavLocation: () => ({ zone: "person", item: mocks.item, person: "", dir: "", lens: "" }),
}));
vi.mock("@/queries/metric-results", () => ({
  useMetricCollectionSet: (
    _collections: unknown,
    entity: { type: string; ids?: string[] },
    range: { from: string; to: string },
    compareTo?: { from: string; to: string }
  ) => {
    mocks.setCalls.push({ entity, range, compareTo });
    return new Map(
      [
        "task_delivery",
        "git_output",
        "collaboration",
        "ai_adoption",
        "wiki",
      ].map((id) => [
        id,
        {
          byKey: mocks.byKey,
          previousByKey: null,
          isPending: mocks.isPending,
          isFetching: false,
          isError: false,
          refetch: vi.fn(),
        },
      ])
    );
  },
}));
vi.mock("@/lib/portal/use-person-cohort", () => ({
  usePersonCohort: () => mocks.cohort,
}));
vi.mock("@/hooks/use-portal-period", () => ({
  usePortalPeriod: () => ({
    period: "month",
    dateRange: { from: "2026-07-01", to: "2026-07-31" },
    compareTo: { from: "2026-06-01", to: "2026-06-30" },
  }),
}));
vi.mock("@/lib/portal/use-person-access", () => ({
  usePersonAccess: () => "allow",
}));

import {
  usePersonSectionCollection,
  usePersonSectionStandings,
} from "./use-person-sections";

const ME = "019e27bc-dec0-7626-81a9-c5524662a6a9";

function metric(
  key: string,
  value: number | null,
  median: number,
  n = 9
): MetricResult {
  return {
    metric_key: key,
    label: key,
    unit: null,
    format: "integer",
    computation: "sum",
    direction: "higher_is_better",
    views: [
      { view: "period", values: [{ entity_id: ME, value }] },
      {
        view: "peer",
        values: [
          {
            entity_id: ME,
            target_value: value,
            p25: median - 2,
            median,
            p75: median + 2,
            min: 0,
            max: median + 5,
            n,
          },
        ],
      },
    ],
  } as MetricResult;
}

function standings() {
  return renderHook(() => usePersonSectionStandings(ME)).result.current;
}

beforeEach(() => {
  mocks.definitions = [];
  mocks.byKey = new Map();
  mocks.isPending = false;
  mocks.cohort = [];
  mocks.item = null;
  mocks.setCalls.length = 0;
});

describe("usePersonSectionCollection", () => {
  const personCalls = () =>
    mocks.setCalls.filter((c) => c.entity.ids?.[0] === ME);

  it("asks for the comparison window on the overview", () => {
    renderHook(() => usePersonSectionCollection(ME));
    expect(personCalls()[0]!.compareTo).toEqual({
      from: "2026-06-01",
      to: "2026-06-30",
    });
  });

  it("drops it once a section is open", () => {
    mocks.item = "git_output";
    renderHook(() => usePersonSectionCollection(ME));
    expect(personCalls()[0]!.compareTo).toBeUndefined();
    expect(personCalls()[0]!.range).toEqual({
      from: "2026-07-01",
      to: "2026-07-31",
    });
  });

  it("keeps one signature per window scope across its consumers", () => {
    renderHook(() => {
      usePersonSectionCollection(ME);
      usePersonSectionStandings(ME);
    });
    const signatures = new Set(personCalls().map((c) => JSON.stringify(c)));
    expect(personCalls().length).toBeGreaterThan(1);
    expect(signatures.size).toBe(1);
  });
});

describe("usePersonSectionStandings", () => {
  it("marks a section whose metric sits below its cohort", () => {
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", 1, 20)]);
    expect(standings().find((s) => s.id === "git_output")).toMatchObject({
      state: "reads",
      status: "warn",
      phrase: expect.stringContaining("behind peers"),
    });
  });

  it("counts a measured zero as data — it is a finding, not a gap", () => {
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", 0, 20)]);
    expect(standings().find((s) => s.id === "git_output")!.state).toBe("reads");
  });

  it("reports no data when nothing in the section has a value", () => {
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", null, 20)]);
    expect(standings().find((s) => s.id === "git_output")!.state).toBe(
      "no_data_reaches_us"
    );
  });

  it("separates a section this person is absent from one nobody is measured in", () => {
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", null, 20)]);

    mocks.definitions = [
      {
        metric_key: "git.default_branch_commits",
        is_enabled: true,
        schema_status: "ok",
        schema_error_code: null,
        last_observed_date: "2026-07-26",
      },
    ];
    expect(standings().find((s) => s.id === "git_output")!.state).toBe(
      "nothing_recorded"
    );

    mocks.definitions = [
      {
        metric_key: "git.default_branch_commits",
        is_enabled: true,
        schema_status: "ok",
        schema_error_code: null,
        last_observed_date: null,
      },
    ];
    expect(standings().find((s) => s.id === "git_output")!.state).toBe(
      "no_data_reaches_us"
    );
  });

  it("does not call a section unmeasured because this viewer's pool is empty", () => {
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", null, 20, 0)]);
    mocks.definitions = [
      {
        metric_key: "git.default_branch_commits",
        is_enabled: true,
        schema_status: "ok",
        schema_error_code: null,
        last_observed_date: "2026-07-26",
      },
    ];
    expect(standings().find((s) => s.id === "git_output")!.state).toBe(
      "nothing_recorded"
    );
  });

  it("stays pending while the queries are, so the nav shows no mark yet", () => {
    mocks.isPending = true;
    expect(standings().every((s) => s.state === "pending")).toBe(true);
  });

  it("covers every section, including ones the response never mentions", () => {
    expect(standings().map((s) => s.id)).toEqual(GROUPS.map((g) => g.id));
  });
});

describe("while the definition listing is still loading", () => {
  it("claims nothing about any section", () => {
    mocks.definitionsPending = true;
    mocks.byKey = normalizeMetricResults([metric("git.default_branch_commits", null, 20)]);
    expect(standings().every((s) => s.state === "pending")).toBe(true);
    mocks.definitionsPending = false;
  });
});
