// @vitest-environment jsdom
import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.hoisted(() => {
  window.__INSIGHT_CONFIG__ = { nav: { planned: ["zone:people/item:scoring"] } };
});

vi.mock("@/components/portal/employees-view", () => ({ EmployeesView: () => null }));
vi.mock("@/components/portal/metrics-view", () => ({ MetricsView: () => null }));
vi.mock("@/components/portal/scoring-view", () => ({
  ScoringScreen: () => <div data-testid="scoring" />,
}));
vi.mock("@/components/portal/team-state-view", () => ({
  TeamStateView: () => <div data-testid="team" />,
}));
vi.mock("@/lib/portal/portal-nav", () => ({
  usePortalNavActions: () => ({ replaceScope: vi.fn() }),
}));
vi.mock("@/lib/portal/route-scope-sync", () => ({ claimScopeSync: () => false }));

import { setPortalShowPlanned } from "@/lib/portal/portal-store";

import { PeopleView } from "./people-view";

beforeEach(() => {
  act(() => setPortalShowPlanned(false));
});

describe("PeopleView · a planned Scoring", () => {
  it("opens Scoring while planned sections are on", () => {
    act(() => setPortalShowPlanned(true));

    render(<PeopleView person="p-1" item="scoring" />);

    expect(screen.getByTestId("scoring")).toBeInTheDocument();
  });

  it("shows the team view on a Scoring link while planned sections are off", () => {
    render(<PeopleView person="p-1" item="scoring" />);

    expect(screen.queryByTestId("scoring")).toBeNull();
    expect(screen.getByTestId("team")).toBeInTheDocument();
  });
});
