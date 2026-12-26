import { screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { ANN, DEV, FOLDER } from "./fixtures";
import { accountExists, installPortalPages, openFromMenu, renderAt, signedInAs } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

const IDENTITIES = "Identities · roles & taxonomy";

describe("the menu entry that is active", () => {
  it.each([
    { entry: "Work profiles", page: "the Work profiles list", path: "/people/work-profiles" },
    { entry: "Work profiles", page: "one Work profile", path: `/people/${DEV}/work-profile` },
    { entry: "My team", page: "a team", path: `/people/${ANN}/team` },
    { entry: "Roster · by role", page: "Roster", path: `/people/${ANN}/team/roster` },
    { entry: "Metrics view", page: "Metrics view", path: `/people/${ANN}/team/metrics` },
    { entry: "Metrics view", page: "Team over time", path: `/people/${ANN}/team/over-time` },
    { entry: "My team", page: "a team path with no person", path: "/people/team" },
    {
      entry: "Roster · by role",
      page: "a Roster path with no person",
      path: "/people/team/roster",
    },
    {
      entry: "Metrics view",
      page: "a Metrics view path with no person",
      path: "/people/team/metrics",
    },
    {
      entry: "Repositories",
      page: "one repository",
      path: "/explore/dev/repositories/acme/web.api",
    },
    {
      entry: IDENTITIES,
      page: "one identity account",
      path: "/manage/identities/accounts/github:1:dev",
    },
    {
      entry: IDENTITIES,
      page: "one identity person",
      path: `/manage/identities/people/${DEV}`,
    },
    {
      entry: IDENTITIES,
      page: "one row of the identity queue",
      path: "/manage/identities/review/github:1:dev",
    },
    { entry: "Dashboards", page: "one dashboard folder", path: `/dashboards/folders/${FOLDER}` },
  ])("is $entry on $page", async ({ entry, path }) => {
    signedInAs(ANN, { admin: true });
    accountExists({ source: "github", source_id: "1", account_id: "dev" });
    renderAt(path);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    if (entry === "Metrics view") await openFromMenu("People");
    await waitFor(() => {
      expect(screen.getByRole("button", { name: entry, hidden: true })).toHaveAttribute(
        "data-active",
      );
    });
  });
});
