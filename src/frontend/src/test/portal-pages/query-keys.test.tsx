import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ANN, BOB, DEV } from "./fixtures";
import {
  installPortalPages,
  NO_ACCESS,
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

const GIT_OUTPUT = { name: "Development · Git output" };

describe("scope on Explore", () => {
  it("keeps the scope of another visible team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${BOB}`);

    expect(await screen.findByRole("heading", GIT_OUTPUT)).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({ scope: BOB });
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });

  it("adds no scope for the team of the reader", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/git-output");

    expect(await screen.findByRole("heading", GIT_OUTPUT)).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("scope");
  });

  it("drops the scope that names the team of the reader and keeps the period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${ANN}&period=quarter`);

    expect(await screen.findByRole("heading", GIT_OUTPUT)).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.search).not.toHaveProperty("scope");
    });
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });
});

describe("the order and the validity of query keys", () => {
  it("opens Explore when scope comes before period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${BOB}&period=quarter`);

    expect(await screen.findByRole("heading", GIT_OUTPUT)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/explore/dev/git-output");
    expect(router.state.location.search).toMatchObject({ scope: BOB, period: "quarter" });
  });

  it("opens Metrics view when metrics comes before period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(
      `/people/${ANN}/team/metrics?metrics=git.default_branch_prs_merged&period=quarter`,
    );

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({
      metrics: "git.default_branch_prs_merged",
      period: "quarter",
    });
  });

  it("opens Explore with the default period when the date range is not valid", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/git-output?from=2026-07-30&to=2026-01-01");

    expect(await screen.findByRole("heading", GIT_OUTPUT)).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("from");
    expect(router.state.location.search).not.toHaveProperty("to");
  });
});

describe("query keys that a page does not read", () => {
  it("drops scope and period on the way from a team to What's new", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt(`/people/${BOB}/team`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await openFromMenu("Manage", "What's new");
    await waitForPath(router, "/manage/news");
    expect(router.state.location.search).not.toHaveProperty("scope");
    expect(router.state.location.search).not.toHaveProperty("period");
  });

  it("drops scope and period from a link to What's new", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt(`/manage/news?period=quarter&scope=${BOB}`);

    await waitForPath(router, "/manage/news");
    expect(router.state.location.search).not.toHaveProperty("period");
    expect(router.state.location.search).not.toHaveProperty("scope");
  });

  it("drops kind from the identities find page", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/manage/identities/find?kind=no_match");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.search).not.toHaveProperty("kind");
    });
  });

  it.each([
    { name: "My team", path: `/people/${ANN}/team`, policy: "org_chart" as const },
    { name: "flat My team", path: "/people/team", policy: "flat" as const },
  ])("drops q from $name", async ({ path, policy }) => {
    signedInAs(ANN, { policy });
    const { router } = renderAt(`${path}?q=foo`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await waitForPath(router, path);
    expect(router.state.location.search).not.toHaveProperty("q");
  });
});

describe("the period on links in a page", () => {
  it("keeps the period when the org tree opens another team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team?period=quarter`);

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Bob Lead" }));
    await waitForPath(router, `/people/${BOB}/team`);
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });

  it("keeps the period when Roster opens a person", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster?period=quarter`);

    await userEvent.click(await screen.findByRole("link", { name: "Dev Report" }));
    await waitForPath(router, `/people/${DEV}`);
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });
});
