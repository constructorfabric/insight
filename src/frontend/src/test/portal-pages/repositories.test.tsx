import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { encodePathValue } from "@/lib/portal/path-value";

import { ANN } from "./fixtures";
import { installPortalPages, renderAt, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

describe("repository paths", () => {
  it.each([
    { repo: "acme/web.api", shownPath: "/explore/dev/repositories/acme/web.api" },
    {
      repo: "acme/web:api.v1 100%",
      shownPath: "/explore/dev/repositories/acme/web%3Aapi.v1 100%25",
    },
  ])("opens $repo from its path, after a reload and after Back", async ({ repo, shownPath }) => {
    const path = `/explore/dev/repositories/${encodePathValue(repo)}`;
    signedInAs(ANN);
    const first = renderAt(path);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    expect(first.router.state.location.pathname).toBe(shownPath);
    first.unmount();

    const { router, history } = renderAt(path);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(shownPath);

    history.push("/explore/dev/repositories");
    await waitForPath(router, "/explore/dev/repositories");
    history.back();
    await waitForPath(router, shownPath);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
  });

  it("opens a ranked repository from the repositories lens and keeps the period", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/repositories?period=quarter");

    expect(
      await screen.findByText("Repositories · ranked by PRs merged · 2 repositories"),
    ).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: "acme/web.api" }));
    await waitForPath(router, "/explore/dev/repositories/acme/web.api");
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
    expect(await screen.findByRole("heading", { name: "acme/web.api" })).toBeInTheDocument();
  });
});
