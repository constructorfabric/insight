import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ANN, ANN_ROSTER, BOB, DEV, EVE, person, rosterOf, ZOE } from "./fixtures";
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

describe("the team in the path", () => {
  it("lists Bob and Dev on Bob's team page and not Ann", async () => {
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team`);

    const team = await loadedPage("page-people-roster");
    expect(await team.findByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(team.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(team.queryByRole("link", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("lists Bob and Dev on Bob's Roster and not Ann", async () => {
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team/roster`);

    const roster = await loadedPage("page-people-employees");
    expect(await roster.findByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(roster.queryByRole("link", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("lists Bob and Dev on Bob's Metrics view and not Ann, with no scope in the URL", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team/metrics`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${BOB}/team/metrics`);
    expect(router.state.location.search).not.toHaveProperty("scope");
    expect(await screen.findByText("Scoped:")).toBeInTheDocument();
    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByRole("button", { name: "Bob Lead" })).toBeInTheDocument();
    expect(metrics.getByRole("button", { name: "Dev Report" })).toBeInTheDocument();
    expect(metrics.queryByRole("button", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("offers Bob and Dev on Bob's Team over time and not Ann", async () => {
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team/over-time`);

    const metrics = await loadedPage("page-people-metrics");
    expect(
      await metrics.findByText(/Bob Lead's team · Current roster · 2 people/),
    ).toBeInTheDocument();
    await userEvent.click(await metrics.findByRole("button", { name: "Compare" }));
    await userEvent.click(await screen.findByText("People and teams"));
    const picker = within(await screen.findByRole("dialog"));
    expect((await picker.findAllByText("Bob Lead")).length).toBeGreaterThan(0);
    expect(picker.getByText("Dev Report")).toBeInTheDocument();
    expect(picker.queryByText("Ann Lead")).not.toBeInTheDocument();
  });

  it("returns to the team of the reader when the Scoped chip closes, and keeps metrics and period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(
      `/people/${BOB}/team/metrics?metrics=git.default_branch_prs_merged&period=quarter`,
    );

    await userEvent.click(await screen.findByRole("button", { name: /Clear scope/ }));
    await waitForPath(router, `/people/${ANN}/team/metrics`);
    expect(router.state.location.search).toMatchObject({
      metrics: "git.default_branch_prs_merged",
      period: "quarter",
    });
  });

  it("shows and hides the section menu with its button on Team over time", async () => {
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team/over-time`);

    await loadedPage("page-people-metrics");
    expect(screen.queryByRole("navigation", { name: "Section navigation" })).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Show menu" }));
    const pane = await sectionPane();
    expect(pane.getByText("Metrics view")).toBeInTheDocument();
    expect(pane.queryByRole("link", { name: "Bob Lead" })).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Hide menu" }));
    expect(screen.queryByRole("navigation", { name: "Section navigation" })).not.toBeInTheDocument();
  });
});

describe("a visible person outside the reporting lines of the reader", () => {
  const zoe = person(ZOE, "Zoe Granted");
  const roster = [...ANN_ROSTER, zoe, person(EVE, "Eve Report", zoe)];

  it.each([
    ["My team", "team", "page-people-roster"],
    ["Roster", "team/roster", "page-people-employees"],
  ])("shows their own team on %s", async (_page, path, testId) => {
    signedInAs(ANN, { roster });
    renderAt(`/people/${ZOE}/${path}`);

    const team = await loadedPage(testId);
    expect(await team.findByRole("link", { name: "Zoe Granted" })).toBeInTheDocument();
    expect(team.getByRole("link", { name: "Eve Report" })).toBeInTheDocument();
    expect(team.queryByRole("link", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("stays in the Roster of the reader", async () => {
    signedInAs(ANN, { roster });
    renderAt(`/people/${ANN}/team/roster`);

    const list = await loadedPage("page-people-employees");
    expect(await list.findByRole("link", { name: "Zoe Granted" })).toBeInTheDocument();
    expect(list.getAllByRole("link").map((link) => link.textContent)).toStrictEqual([
      "Ann Lead",
      "Bob Lead",
      "Dev Report",
      "Eve Report",
      "Zoe Granted",
    ]);
  });

  it("stays in the Roster of an old link with Direct reports only", async () => {
    signedInAs(ANN, { roster });
    const { router } = renderAt(`/people/${ANN}/team/roster?direct=true`);

    const list = await loadedPage("page-people-employees");
    expect(await list.findByRole("link", { name: "Zoe Granted" })).toBeInTheDocument();
    expect(list.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("direct");
  });

  it.each([
    ["team", "page-people-roster"],
    ["team/roster", "page-people-employees"],
  ])("opens on %s for a reader with no reports", async (path, testId) => {
    signedInAs(DEV, { roster: [...rosterOf(DEV), zoe, person(EVE, "Eve Report", zoe)] });
    renderAt(`/people/${ZOE}/${path}`);

    const team = await loadedPage(testId);
    expect(await team.findByRole("link", { name: "Zoe Granted" })).toBeInTheDocument();
    expect(team.getByRole("link", { name: "Eve Report" })).toBeInTheDocument();
  });

  it("opens the Work profile of a visible person for a reader with no reports", async () => {
    signedInAs(DEV, { roster: [...rosterOf(DEV), zoe, person(EVE, "Eve Report", zoe)] });
    const { router } = renderAt(`/people/${EVE}/work-profile`);

    expect(await screen.findByTestId("scoring-total")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${EVE}/work-profile`);
  });
});

describe("a flat install", () => {
  it.each([
    ["a lead", ANN],
    ["a person with no reports", DEV],
  ])("lists every person on Roster to %s, with no person id in the path", async (_reader, reader) => {
    signedInAs(reader, { policy: "flat" });
    const { router } = renderAt("/people/team/roster");

    const roster = await loadedPage("page-people-employees");
    expect(router.state.location.pathname).toBe("/people/team/roster");
    expect(await roster.findByRole("link", { name: "Ann Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
  });
});
