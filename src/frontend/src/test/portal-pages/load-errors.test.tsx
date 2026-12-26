import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import * as identityClient from "@/api/identity-client";

import { ANN, BOB, DEV, FOLDER } from "./fixtures";
import {
  installPortalPages,
  loadedPage,
  NO_ACCESS,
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

describe("a read that fails shows Retry", () => {
  it("shows Retry and not the no-access page on a person page when the roster read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    renderAt(`/people/${DEV}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });

  it("shows Retry and no profile on Work profiles when the roster read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    renderAt("/people/work-profiles");

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText("Dev Report")).not.toBeInTheDocument();
  });

  it("opens the team page after Retry when the identity read failed", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    renderAt(`/people/${ANN}/team`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByTestId("page-people-roster")).not.toBeInTheDocument();

    signedInAs(ANN);
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByTestId("page-people-roster")).toBeInTheDocument();
  });

  it("opens the target of an old Work profile link after Retry when the identity read failed", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    const { router } = renderAt(`/people/${ANN}/team/score`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByTestId("page-people-roster")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Team" })).not.toBeInTheDocument();

    signedInAs(ANN);
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitForPath(router, "/people/work-profiles");
  });

  it("shows Retry and no metrics on an old Team over time link when the identity read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    renderAt(`/people/${ANN}/team/metrics?team=${BOB}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Metrics view" })).not.toBeInTheDocument();
  });

  it("shows Retry and not the no-access page on a folder when the folder read fails", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchFolders).mockRejectedValue(new Error("folders"));
    renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });

  it("shows Retry and not the no-access page on a dashboard when the network fails", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(new Error("network"));
    renderAt("/dashboards/engineering");

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });
});

describe("a page that is already open", () => {
  it("keeps the page when a later roster read fails", async () => {
    signedInAs(ANN);
    const { queryClient } = renderAt(`/people/${ANN}/team`);
    await loadedPage("page-people-roster");

    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    await queryClient.refetchQueries();
    await waitFor(() => {
      expect(
        queryClient.getQueryCache().getAll().filter((query) => query.state.status === "error").length,
      ).toBeGreaterThan(1);
    });

    const team = await loadedPage("page-people-roster");
    expect(team.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });
});
