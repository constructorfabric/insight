// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("@/components/portal/employees-view", () => ({ EmployeesView: () => null }));
vi.mock("@/components/portal/metrics-view", () => ({
  MetricsView: () => <div data-testid="metrics" />,
}));
vi.mock("@/components/portal/team-state-view", () => ({
  TeamStateView: () => <div data-testid="team" />,
}));

import { PeopleView } from "./people-view";

describe("PeopleView", () => {
  it("opens Metrics view for Team over time", () => {
    render(<PeopleView item="over-time" />);

    expect(screen.getByTestId("metrics")).toBeInTheDocument();
  });
});
