import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import * as scoringClient from "@/api/scoring-client";

import { ANN, DEV, rosterOf } from "./fixtures";
import {
  installPortalPages,
  NO_ACCESS,
  openFromMenu,
  renderAt,
  signedInAs,
  signedInWithNoReports,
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

describe("Work profile paths", () => {
  it("opens the list with no person id in the path", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/work-profiles");
  });

  it("opens a profile from the list at the person on the page, with no id of the reader", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/people/work-profiles");

    await userEvent.click(await screen.findByRole("button", { name: /Dev Report/ }));
    await waitForPath(router, `/people/${DEV}/work-profile`);
    expect(router.state.location.search).not.toHaveProperty("focus");
  });

  it("opens the own profile when a reader with no reports picks Work profile", async () => {
    signedInWithNoReports(DEV);
    const { router } = renderAt("/home");

    await openFromMenu("People", "Work profile");
    await waitForPath(router, `/people/${DEV}/work-profile`);
  });

  it("sends a reader with no reports from the list path to their own profile", async () => {
    signedInWithNoReports(DEV);
    const { router } = renderAt("/people/work-profiles");

    await waitForPath(router, `/people/${DEV}/work-profile`);
    expect(await screen.findByRole("heading", { name: /Dev Report/ })).toBeInTheDocument();
  });

  it("opens the own profile of a reader with no reports in a flat install", async () => {
    signedInAs(DEV, { policy: "flat", roster: rosterOf(DEV, ANN) });
    const { router } = renderAt("/home");

    await openFromMenu("People", "Work profile");
    await waitForPath(router, `/people/${DEV}/work-profile`);
  });
});

describe.each(["hide", "planned"])("an install that marks Work profiles as %s", (mark) => {
  beforeEach(() => {
    window.__INSIGHT_CONFIG__ = { nav: { [mark]: ["zone:people/item:scoring"] } };
  });

  afterEach(() => {
    window.__INSIGHT_CONFIG__ = undefined;
  });

  it("shows no menu entry and no list on the list path", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/work-profiles");
    await openFromMenu("People");
    expect(screen.queryByText("Work profiles")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Work profiles" })).toBeNull();
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalled();
  });

  it("shows no profile on the person path", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    expect(screen.queryByRole("heading", { name: /Work profile/ })).toBeNull();
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalled();
  });
});
