import { QueryClient } from "@tanstack/react-query";
import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as scoringClient from "@/api/scoring-client";
import { rememberChoice } from "@/lib/portal/portal-choices";

import { ANN, DEV, ENGINEER, UNKNOWN_ROLE } from "./fixtures";
import { installPortalPages, openFromMenu, renderAt, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

type Page = ReturnType<typeof renderAt>;

async function pickEngineersByName({ router }: Page) {
  expect(await screen.findByText("Dev Report")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("tab", { name: "Engineer" }));
  await userEvent.click(screen.getByRole("button", { name: "Person" }));
  await waitFor(() => {
    expect(router.state.location.search).toMatchObject({ role: ENGINEER, sort: "name" });
  });
}

async function openDevProfile({ router }: Page) {
  await userEvent.click(screen.getByRole("button", { name: "Dev Report" }));
  await waitForPath(router, `/people/${DEV}/work-profile`);
}

async function waitForList({ router }: Page, search: Record<string, unknown>) {
  await waitFor(() => {
    expect(router.state.location.pathname).toBe("/people/work-profiles");
    expect(router.state.location.search).toMatchObject(search);
  });
}

describe("the role and the sort of Work profiles", () => {
  it("stay after Back from a profile", async () => {
    signedInAs(ANN);
    const page = renderAt("/people/work-profiles");

    await pickEngineersByName(page);
    await openDevProfile(page);
    page.history.back();
    await waitForList(page, { role: ENGINEER, sort: "name" });
  });

  it("stay when the pane opens the list from a profile, and the profile does not read them", async () => {
    signedInAs(ANN);
    const page = renderAt("/people/work-profiles");

    await pickEngineersByName(page);
    await openDevProfile(page);
    expect(page.router.state.location.search).not.toHaveProperty("sort");
    await userEvent.click(screen.getByText("Work profiles"));
    await waitForList(page, { role: ENGINEER, sort: "name" });
  });

  it("stay on the next visit from the menu", async () => {
    signedInAs(ANN);
    const page = renderAt("/people/work-profiles");

    await pickEngineersByName(page);
    window.sessionStorage.clear();
    await openFromMenu("Home");
    await waitForPath(page.router, "/home");
    await openFromMenu("People", "Work profiles");
    await waitForList(page, { role: ENGINEER, sort: "name" });
  });

  it("keep a sort with no role after Back and after the menu", async () => {
    signedInAs(ANN);
    const page = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Person" }));
    await waitForList(page, { sort: "name" });
    await openDevProfile(page);
    page.history.back();
    await waitForList(page, { sort: "name" });

    await openFromMenu("Home");
    await waitForPath(page.router, "/home");
    await openFromMenu("People", "Work profiles");
    await waitForList(page, { sort: "name" });
  });

  it("stay when a profile returns to the list of a link", async () => {
    signedInAs(ANN);
    const page = renderAt(`/people/work-profiles?role=${ENGINEER}&sort=name`);

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await openDevProfile(page);
    await userEvent.click(await screen.findByRole("button", { name: /All profiles/ }));
    await waitForList(page, { role: ENGINEER, sort: "name" });
  });
});

describe("a stored role that does not exist", () => {
  it.each([
    ["is not a role id", "not-a-role"],
    ["names no role", UNKNOWN_ROLE],
  ])("is ignored by the menu when it %s", async (_reason, role) => {
    rememberChoice(ANN, "role", role, "work-profiles");
    signedInAs(ANN);
    const { router } = renderAt("/home");

    await openFromMenu("People", "Work profiles");
    await waitForPath(router, "/people/work-profiles");
    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(screen.queryByText("This role was not found.")).not.toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("role");
  });

  it("is not requested when the roles are already loaded", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    signedInAs(ANN);
    const first = renderAt("/people/work-profiles", queryClient);
    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    first.unmount();

    rememberChoice(ANN, "role", UNKNOWN_ROLE, "work-profiles");
    const { router } = renderAt("/home", queryClient);
    await openFromMenu("People", "Work profiles");
    await waitForPath(router, "/people/work-profiles");
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalledWith(UNKNOWN_ROLE);
    expect(router.state.location.search).not.toHaveProperty("role");
  });
});
