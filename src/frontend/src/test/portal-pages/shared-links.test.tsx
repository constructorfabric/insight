import { screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import * as scoringClient from "@/api/scoring-client";
import { authStore } from "@/auth/auth-store";
import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";

import {
  ANN,
  BOB,
  DEV,
  ENGINEER,
  scoreList,
  scoreListOfRole,
  UNKNOWN_ROLE,
} from "./fixtures";
import { installPortalPages, renderAt, signedInAs } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

describe("a link that two readers open", () => {
  it("shows the same scope and period on Explore, whatever each reader stored", async () => {
    rememberChoice(ANN, "period", "week");
    rememberChoice(ANN, "team", ANN);
    rememberChoice(BOB, "period", "month");
    rememberChoice(BOB, "team", BOB);

    for (const reader of [ANN, BOB]) {
      signedInAs(reader);
      const { router, unmount } = renderAt(`/explore/dev/git-output?scope=${DEV}&period=quarter`);

      expect(
        await screen.findByRole("heading", { name: "Development · Git output" }),
      ).toBeInTheDocument();
      expect(router.state.location.pathname).toBe("/explore/dev/git-output");
      expect(router.state.location.search).toMatchObject({ scope: DEV, period: "quarter" });
      unmount();
      authStore.reset();
    }
  });

  it("shows the month and the own team when the link names no period and no scope", async () => {
    rememberChoice(ANN, "period", "week");
    rememberChoice(ANN, "team", BOB);
    rememberChoice(BOB, "period", "quarter");

    for (const reader of [ANN, BOB]) {
      signedInAs(reader);
      const { router, unmount } = renderAt("/explore/dev/git-output");

      expect(
        await screen.findByRole("heading", { name: "Development · Git output" }),
      ).toBeInTheDocument();
      expect(screen.getByRole("button", { name: /Month/ })).toHaveAttribute("aria-pressed", "true");
      expect({ ...router.state.location.search }).toStrictEqual({});
      unmount();
      authStore.reset();
    }
  });

  it("shows the same weeks and change date on Team over time", async () => {
    for (const reader of [ANN, BOB]) {
      signedInAs(reader);
      const { router, unmount } = renderAt(
        `/people/${BOB}/team/over-time?weeks=2&change=2026-10-15`,
      );

      expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
      expect(
        await screen.findByRole("heading", { name: "Change date · 15 Oct" }),
      ).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "2 weeks" })).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team/over-time`);
      expect(router.state.location.search).toMatchObject({ weeks: 2, change: "2026-10-15" });
      unmount();
      authStore.reset();
    }
  });
});

describe("a link does not change the stored choices of the reader", () => {
  it("keeps the stored team when a link opens another team", async () => {
    rememberChoice(ANN, "team", ANN);
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    expect(readStoredChoices(ANN).team).toBe(ANN);
  });

  it("stores no weeks and no change date when a Team over time link opens", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ANN}/team/over-time?weeks=4&change=2026-10-15`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["over-time"]).toBeUndefined();
  });

  it("keeps the stored role when a link names a role that does not exist", async () => {
    rememberChoice(ANN, "role", ENGINEER, "work-profiles");
    signedInAs(ANN);
    renderAt(`/people/work-profiles?role=${UNKNOWN_ROLE}`);

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["work-profiles"]?.role).toBe(ENGINEER);
  });

  it("keeps the stored role when a link names a role that matches nobody", async () => {
    const emptyRole = "00000000-0000-4000-8000-0000000000a3";
    rememberChoice(ANN, "role", ENGINEER, "work-profiles");
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreList).mockImplementation(async (role) =>
      role === emptyRole ? scoreList({ people: [] }) : scoreListOfRole(role),
    );
    const { router } = renderAt(`/people/work-profiles?role=${emptyRole}`);

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["work-profiles"]?.role).toBe(ENGINEER);
    expect(router.state.location.pathname).toBe("/people/work-profiles");
  });
});
