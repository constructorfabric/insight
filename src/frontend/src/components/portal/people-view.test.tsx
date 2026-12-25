// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("@/components/portal/employees-view", () => ({ EmployeesView: () => null }));
vi.mock("@/components/portal/metrics-view", () => ({ MetricsView: () => null }));
vi.mock("@/components/portal/team-state-view", () => ({
  TeamStateView: () => <div data-testid="team" />,
}));
vi.mock("@/lib/portal/portal-nav", () => ({
  usePortalNavActions: () => ({ replaceScope: vi.fn() }),
}));
vi.mock("@/lib/portal/route-scope-sync", () => ({ claimScopeSync: () => false }));

import { PeopleView } from "./people-view";

describe("PeopleView", () => {
  it("opens the team view for a scoring item that now lives on its own path", () => {
    render(<PeopleView person="p-1" item="scoring" />);

    expect(screen.getByTestId("team")).toBeInTheDocument();
  });
});
