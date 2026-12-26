import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ANN } from "./fixtures";
import { installPortalPages, openFromMenu, renderAt, signedInAs } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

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

  it("keeps custom dates on the next visit", async () => {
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
});
