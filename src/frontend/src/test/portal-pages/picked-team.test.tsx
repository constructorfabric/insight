import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";

import { ANN, BOB, DEV } from "./fixtures";
import {
  installPortalPages,
  loadedPage,
  openFromMenu,
  renderAt,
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

describe("the Scoped chip", () => {
  it.each([
    ["My team", "team"],
    ["Roster", "team/roster"],
    ["Metrics view", "team/metrics"],
    ["Team over time", "team/over-time"],
  ])("names another team on %s, and its close opens the own team and forgets the stored team", async (_page, item) => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/${item}`);

    expect(await screen.findByText("Scoped:")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /Clear scope Bob Lead/ }));
    await waitForPath(router, `/people/${ANN}/${item}`);
    expect(screen.queryByText("Scoped:")).not.toBeInTheDocument();
    expect(readStoredChoices(ANN).team).toBeUndefined();
  });

  it("does not show on the own team", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ANN}/team`);

    await loadedPage("page-people-roster");
    expect(screen.queryByText("Scoped:")).not.toBeInTheDocument();
  });

  it("shows the own team after its close, with no filter of the other team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team?direct=true&members=${DEV}&period=quarter`);

    await userEvent.click(await screen.findByRole("button", { name: /Clear scope Bob Lead/ }));
    await waitForPath(router, `/people/${ANN}/team`);
    expect({ ...router.state.location.search }).toStrictEqual({ period: "quarter" });
    const team = await loadedPage("page-people-roster");
    expect(await team.findByRole("link", { name: "Ann Lead" })).toBeInTheDocument();
    expect(team.getByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
  });
});

describe("Direct reports only", () => {
  it("goes from My team to Explore for the same team, and not to another team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team`);

    await loadedPage("page-people-roster");
    await userEvent.click(await screen.findByRole("switch", { name: "Direct reports only" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ direct: true });
    });

    await openFromMenu("Explore");
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ direct: true });

    rememberChoice(ANN, "team", BOB);
    await openFromMenu("Home");
    await waitForPath(router, "/home");
    await openFromMenu("Explore");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ scope: BOB });
    });
    expect(router.state.location.search).not.toHaveProperty("direct");
  });
});

describe("a team that the reader picks in Metrics view", () => {
  it("opens Team over time for that team and stores the team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/metrics`);

    await loadedPage("page-people-metrics");
    await userEvent.click(await screen.findByRole("button", { name: "Compare" }));
    await userEvent.click(await screen.findByText("Team over time"));
    await userEvent.click(await screen.findByRole("radio", { name: /Bob Lead/ }));
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    await waitForPath(router, `/people/${BOB}/team/over-time`);
    expect(readStoredChoices(ANN).team).toBe(BOB);
  });
});

describe("the stored comparison of Metrics view", () => {
  it("does not open on a team that does not have those people", async () => {
    rememberChoice(ANN, "compare", `${ANN},${DEV}`, "metrics");
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const { router } = renderAt("/home");

    await openFromMenu("People", "Metrics view");
    await waitForPath(router, `/people/${BOB}/team/metrics`);
    expect(router.state.location.search).not.toHaveProperty("compare");
    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByRole("button", { name: "Bob Lead" })).toBeInTheDocument();
  });

  it("shows the whole team when a link compares people of another team", async () => {
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team/metrics?compare=${ANN}`);

    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByRole("button", { name: "Bob Lead" })).toBeInTheDocument();
    expect(metrics.queryByRole("button", { name: "Exit compare" })).not.toBeInTheDocument();
  });
});
