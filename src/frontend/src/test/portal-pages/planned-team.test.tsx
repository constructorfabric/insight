import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { VisibilityPolicy } from "@/api/identity-client";

import { setPortalShowPlanned } from "@/lib/portal/portal-store";

import { ANN, BOB } from "./fixtures";
import {
  installPortalPages,
  loadedPage,
  renderAt,
  sectionPane,
  signedInAs,
  waitForPath,
} from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

function planned(...items: string[]): void {
  window.__INSIGHT_CONFIG__ = {
    nav: { planned: items.map((item) => `zone:people/item:${item}`) },
  };
}

afterEach(() => {
  setPortalShowPlanned(false);
  delete window.__INSIGHT_CONFIG__;
});

describe("an install that plans My team", () => {
  beforeEach(() => planned("roster", "scoring"));

  const LINKS: [VisibilityPolicy, string, string][] = [
    ["org_chart", `/people/${BOB}/team`, `/people/${BOB}/team/roster`],
    ["flat", "/people/team", "/people/team/roster"],
    ["flat", `/people/${ANN}/team`, "/people/team/roster"],
  ];

  it.each(LINKS)("opens Roster at its own path with the %s policy from %s", async (policy, from, to) => {
    signedInAs(ANN, { policy });
    const { router, history } = renderAt(from);

    await waitForPath(router, to);
    await loadedPage("page-people-employees");
    expect(history.length).toBe(1);
  });

  it("keeps the search text of Roster from a team link", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team`);

    const roster = await loadedPage("page-people-employees");
    await userEvent.type(roster.getByRole("textbox"), "dev");

    expect(roster.getByRole("textbox")).toHaveValue("dev");
    expect(await roster.findByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(roster.queryByRole("link", { name: "Bob Lead" })).not.toBeInTheDocument();
    await vi.waitFor(() => expect(router.state.location.search).toMatchObject({ q: "dev" }));
  });

  it("opens My team while planned sections are on", async () => {
    setPortalShowPlanned(true);
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team`);

    await loadedPage("page-people-roster");
    expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
  });

  it("opens Roster of a lead from the organization tree", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster`);

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: /Bob Lead/ }));
    await waitForPath(router, `/people/${BOB}/team/roster`);
  });
});

describe("an install that plans other team pages", () => {
  it.each([
    ["Roster", ["employees"], "roster", "", "page-people-roster"],
    ["Metrics view", ["metrics"], "metrics", "", "page-people-roster"],
    ["Metrics view", ["metrics"], "over-time", "", "page-people-roster"],
    ["My team and Roster", ["roster", "employees"], "roster", "/metrics", "page-people-metrics"],
  ])("sends %s to the first page that is ready", async (_page, items, from, to, testId) => {
    planned(...items);
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team/${from}`);

    await waitForPath(router, `/people/${BOB}/team${to}`);
    await loadedPage(testId);
  });

  it("sends a team page to Work profiles when no other page is ready", async () => {
    planned("roster", "employees", "metrics", "median-by-role");
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team`);

    await waitForPath(router, "/people/work-profiles");
  });
});
