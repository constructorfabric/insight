import { QueryClient } from "@tanstack/react-query";
import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as metricDefinitions from "@/api/metric-definitions-client";
import * as metricResults from "@/api/metric-results-client";
import { rememberChoice, rememberPageChoice } from "@/lib/portal/portal-choices";

import { ANN, BOB, metricDefinition } from "./fixtures";
import { installPortalPages, openFromMenu, renderAt, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

const UNKNOWN_METRIC = "git.not_a_real_metric";

describe("the stored choices of Metrics view", () => {
  it.each([
    ["is not a metric key", "not-a-metric"],
    ["is not in the catalogue", UNKNOWN_METRIC],
  ])("ignore a stored metric that %s", async (_reason, metric) => {
    rememberChoice(ANN, "metrics", metric, "metrics");
    signedInAs(ANN);
    const { router } = renderAt("/home");

    await openFromMenu("People", "Metrics view");
    await waitForPath(router, `/people/${ANN}/team/metrics`);
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Metrics: 0 of/ })).not.toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("metrics");
  });

  it("do not request an unknown stored metric when the catalogue is already loaded", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    signedInAs(ANN);
    const first = renderAt(`/people/${ANN}/team/metrics`, queryClient);
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    first.unmount();

    rememberChoice(ANN, "metrics", UNKNOWN_METRIC, "metrics");
    const { router } = renderAt("/home", queryClient);
    await openFromMenu("People", "Metrics view");
    await waitForPath(router, `/people/${ANN}/team/metrics`);
    expect(router.state.location.search).not.toHaveProperty("metrics");
    const requested = vi
      .mocked(metricResults.queryMetricResults)
      .mock.calls.flatMap(([body]) => body.metrics.map((metric) => metric.metric_key));
    expect(requested).not.toContain(UNKNOWN_METRIC);
  });

  it("restore the compared people from the menu", async () => {
    rememberPageChoice(ANN, `/people/${ANN}/team/metrics`, "compare", `${ANN},${BOB}`);
    signedInAs(ANN);
    const { router } = renderAt("/home");

    await openFromMenu("People", "Metrics view");
    await waitForPath(router, `/people/${ANN}/team/metrics`);
    expect(router.state.location.search).toMatchObject({ compare: `${ANN},${BOB}` });
  });
});

describe("the stored choices of Team over time", () => {
  it("return when the reader compares a team again", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/over-time?weeks=2&change=2026-10-15`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "4 weeks" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ weeks: 4 });
    });

    await userEvent.click(screen.getByRole("button", { name: "Exit compare" }));
    await waitForPath(router, `/people/${ANN}/team/metrics`);
    expect(router.state.location.search).not.toHaveProperty("weeks");
    await userEvent.click(await screen.findByRole("button", { name: "Compare" }));
    await userEvent.click(await screen.findByRole("button", { name: "Team over time" }));
    await userEvent.click(await screen.findByRole("radio", { name: /Bob Lead/ }));
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    await waitForPath(router, `/people/${BOB}/team/over-time`);
    expect(router.state.location.search).toMatchObject({ weeks: 4, change: "2026-10-15" });
  });
});

describe("the stored choices of Report builder", () => {
  it("restore metrics and grain from the menu, and a copied link shows the same choice", async () => {
    const chosen = { metrics: "git.default_branch_commits", grain: "week" };
    signedInAs(ANN);
    vi.mocked(metricDefinitions.listMetricDefinitions).mockResolvedValue({
      metrics: [{ ...metricDefinition(chosen.metrics, "Commits"), dimensions: [] }],
    });
    const first = renderAt("/reports/report-builder");

    await userEvent.click(await screen.findByRole("checkbox", { name: "Commits" }));
    await userEvent.click(screen.getByRole("button", { name: "Weekly" }));
    await waitFor(() => {
      expect(first.router.state.location.search).toMatchObject(chosen);
    });

    await openFromMenu("Home");
    await openFromMenu("Reports");
    await waitFor(() => {
      expect(first.router.state.location.pathname.startsWith("/reports")).toBe(true);
      expect(first.router.state.location.search).toMatchObject(chosen);
    });

    const copied = `${first.router.state.location.pathname}?${new URLSearchParams(chosen)}`;
    first.unmount();
    signedInAs(BOB);
    renderAt(copied);
    expect(await screen.findByRole("checkbox", { name: "Commits" })).toBeChecked();
    expect(screen.getByRole("button", { name: "Weekly" })).toHaveAttribute("aria-pressed", "true");
  });
});
