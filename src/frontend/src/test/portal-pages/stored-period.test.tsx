import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { rememberChoice } from "@/lib/portal/portal-choices";

import { ANN, BOB, DEV } from "./fixtures";
import {
  installPortalPages,
  openFromMenu,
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

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 10, 5));
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the stored period", () => {
  it("does not change a link with no period, and returns from the menu", async () => {
    signedInAs(ANN);
    const first = renderAt("/home");
    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /Quarter/ }));
    await waitFor(() => {
      expect(first.router.state.location.search).toMatchObject({ period: "quarter" });
    });
    first.unmount();

    const { router } = renderAt("/explore/dev/git-output");
    expect(
      await screen.findByRole("heading", { name: "Development · Git output" }),
    ).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("period");
    expect(screen.getByRole("button", { name: /Month/ })).toHaveAttribute("aria-pressed", "true");

    await openFromMenu("Home");
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
      expect(router.state.location.search).toMatchObject({ period: "quarter" });
    });
    expect(screen.getByRole("button", { name: /Quarter/ })).toHaveAttribute("aria-pressed", "true");
  });

  it("keeps custom dates on the next visit in the same tab", async () => {
    signedInAs(ANN);
    const first = renderAt("/home?from=2026-07-01&to=2026-07-15");
    await userEvent.click(await screen.findByText("1 Jul – 15 Jul"));
    await userEvent.click(await screen.findByRole("button", { name: "Apply" }));
    first.unmount();

    const { router } = renderAt("/");
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
      expect(router.state.location.search).toMatchObject({ from: "2026-07-01", to: "2026-07-15" });
    });
  });

  it("opens a new tab on the stored period, without the custom dates of the closed tab", async () => {
    rememberChoice(ANN, "period", "quarter");
    rememberChoice(ANN, "from", "2026-07-01");
    rememberChoice(ANN, "to", "2026-07-15");
    window.sessionStorage.clear();
    signedInAs(ANN);
    const { router } = renderAt("/");

    await waitForPath(router, "/home");
    expect({ ...router.state.location.search }).toStrictEqual({ period: "quarter" });
  });

  it("goes with the stored team to the Explore entry that the reader picks after a link", async () => {
    rememberChoice(ANN, "period", "quarter");
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/git-output");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByText("Delivery"));
    await waitForPath(router, "/explore/dev/delivery");
    expect({ ...router.state.location.search }).toStrictEqual({ period: "quarter", scope: BOB });
  });

  it("does not replace the choices of a link when the reader picks an Explore entry", async () => {
    rememberChoice(ANN, "period", "quarter");
    rememberChoice(ANN, "team", BOB);
    rememberChoice(ANN, "direct", BOB);
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?period=week&scope=${DEV}`);

    const pane = await sectionPane();
    await userEvent.click(await pane.findByText("Delivery"));
    await waitForPath(router, "/explore/dev/delivery");
    expect({ ...router.state.location.search }).toStrictEqual({ period: "week", scope: DEV });
  });

  it("loses to the period of a link to the root path", async () => {
    rememberChoice(ANN, "from", "2026-10-01");
    rememberChoice(ANN, "to", "2026-10-15");
    signedInAs(ANN);
    const { router } = renderAt("/?period=quarter");

    await waitForPath(router, "/home");
    expect({ ...router.state.location.search }).toStrictEqual({ period: "quarter" });
  });
});
