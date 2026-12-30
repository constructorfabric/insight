import { waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { rememberChoice } from "@/lib/portal/portal-choices";

import { ANN, DEV } from "./fixtures";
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

describe("the stored sort and filters of a list", () => {
  it("keep the My team sort after Back and after the menu", async () => {
    signedInAs(ANN);
    const { router, history } = renderAt(`/people/${ANN}/team`);
    const waitForSortedTeam = () =>
      waitFor(() => {
        expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
        expect(router.state.location.search).toMatchObject({ sort: "name" });
      });

    const team = await loadedPage("page-people-roster");
    expect(await team.findByRole("link", { name: "Ann Lead" })).toBeInTheDocument();
    await userEvent.click(team.getByRole("button", { name: "Person" }));
    await waitForSortedTeam();

    await userEvent.click(team.getByRole("link", { name: "Dev Report" }));
    await waitForPath(router, `/people/${DEV}`);
    history.back();
    await waitForSortedTeam();

    await openFromMenu("Home");
    await waitForPath(router, "/home");
    await openFromMenu("People", "My team");
    await waitForSortedTeam();
  });

  it("restore the tag and the owner of the dashboards list from the menu", async () => {
    rememberChoice(ANN, "tag", JSON.stringify(["Ops"]), "dashboards");
    rememberChoice(ANN, "owned", "me", "dashboards");
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/home");

    await openFromMenu("Dashboards");
    await waitForPath(router, "/dashboards");
    expect(router.state.location.search).toMatchObject({ owned: "me" });
    expect(router.state.location.search.tag).toEqual(["Ops"]);
  });

  it("restore the source and the kind of the identities list from the menu", async () => {
    rememberChoice(ANN, "src", "github", "identities");
    rememberChoice(ANN, "kind", "confirm", "identities");
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/home");

    await openFromMenu("Manage", "Identities · roles & taxonomy");
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/manage/identities")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ src: "github", kind: "confirm" });
  });
});
