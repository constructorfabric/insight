import { screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import * as identityClient from "@/api/identity-client";
import * as metricResults from "@/api/metric-results-client";
import * as scoringClient from "@/api/scoring-client";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";

import { ANN, DEV, EVE, FOLDER, MISSING, ZOE } from "./fixtures";
import {
  installPortalPages,
  NO_ACCESS,
  renderAt,
  signedInAs,
  signedInWithNoReports,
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

describe("access to a Work profile", () => {
  it("shows a person their own profile", async () => {
    signedInWithNoReports(DEV);
    renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByRole("heading", { name: /Dev Report/ })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Home" })).not.toBeInTheDocument();
  });

  it("shows the no-access page to a peer and does not read the score", async () => {
    signedInWithNoReports(EVE);
    const { router } = renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Home" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
  });

  it("shows the same no-access page for a missing person and for a person outside the team", async () => {
    signedInAs(ANN);
    const missing = renderAt(`/people/${MISSING}/work-profile`);
    const missingText = (await screen.findByText(NO_ACCESS)).textContent;
    missing.unmount();

    renderAt(`/people/${ZOE}/work-profile`);
    expect((await screen.findByText(NO_ACCESS)).textContent).toBe(missingText);
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
  });

  it("shows the no-access page when the server denies the score", async () => {
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreDetail).mockRejectedValue(
      new customClient.CustomApiError(403, {}),
    );
    renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
  });

  it("tells a person that their own profile has no score", async () => {
    signedInWithNoReports(DEV);
    vi.mocked(scoringClient.fetchScoreDetail).mockRejectedValue(
      new customClient.CustomApiError(404, {}),
    );
    renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText("This score was not found.")).toBeInTheDocument();
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });
});

describe("access to a person page", () => {
  it("shows the same no-access page for a missing person and for a person outside the team, and reads no data", async () => {
    signedInAs(ANN);
    const missing = renderAt(`/people/${MISSING}`);
    const missingText = (await screen.findByText(NO_ACCESS)).textContent;
    missing.unmount();

    renderAt(`/people/${ZOE}`);
    expect((await screen.findByText(NO_ACCESS)).textContent).toBe(missingText);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
    expect(identityClient.getPerson).not.toHaveBeenCalledWith(ZOE, expect.anything());
  });

  it("does not list the sections of a person whose page the reader cannot open", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ZOE}`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(screen.queryByText("At a glance")).not.toBeInTheDocument();
  });

  it("shows the no-access page for a malformed person id", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/people/not-a-person");

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/not-a-person");
  });
});

describe("access of a session with no person", () => {
  it.each([`/people/${ANN}`, `/people/${ANN}/team`, `/people/${ANN}/work-profile`, "/people/team"])(
    "shows the no-access page at %s",
    async (path) => {
      signedInAs("", { roster: [] });
      renderAt(path);

      expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
      expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
    },
  );
});

describe("access to a team", () => {
  it("shows the no-access page for a team outside the roster of a lead and asks for no metrics", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ZOE}/team`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${ZOE}/team`);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });

  it.each(["team", "team/roster", "team/metrics", "work-profile"])(
    "shows the no-access page for the %s of another person to a reader with no reports",
    async (page) => {
      signedInWithNoReports(DEV);
      const { router } = renderAt(`/people/${ANN}/${page}`);

      expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
      expect(router.state.location.pathname).toBe(`/people/${ANN}/${page}`);
      expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
    },
  );

  it.each([
    ["/explore/dev/git-output", "heading", "Development · Git output"],
    ["/explore/ai", "heading", "AI & Cost"],
    ["/reports/builder", "button", "Weekly"],
  ])("shows the no-access page for a missing scope on %s and asks for no metrics", async (path, role, name) => {
    signedInAs(ANN);
    const { router } = renderAt(`${path}?scope=${MISSING}`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(path);
    expect(screen.queryByRole(role, { name })).not.toBeInTheDocument();
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });

  it.each([
    ["Explore", "/explore/dev/git-output"],
    ["AI & Cost", "/explore/ai"],
  ])("shows the no-access page on %s to a reader with no reports", async (_page, path) => {
    signedInWithNoReports(DEV);
    const { router } = renderAt(path);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(path);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });
});

describe("access to a dashboard", () => {
  it("shows the no-access page for a folder that the reader cannot see", async () => {
    signedInAs(DEV);
    vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [], unfiled: 0 });
    renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
  });

  it("shows the no-access page with no Retry for a missing dashboard", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(
      new customClient.CustomApiError(404, { title: "not found" }),
    );
    renderAt("/dashboards/does-not-exist");

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });
});

describe("access to Manage", () => {
  it.each([
    ["a person with no reports", DEV],
    ["a lead", ANN],
  ])("shows the no-access page to %s who is not an administrator", async (_reader, personId) => {
    signedInAs(personId);
    const { router } = renderAt("/manage/identities");

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/manage/identities");
  });

  it("shows the no-access page for a missing identity account", async () => {
    signedInAs(ANN, { admin: true });
    const key = accountKey({ source: "github", source_id: "host", account_id: "missing-acct" });
    renderAt(`/manage/identities/accounts/${encodePathValue(key)}`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(screen.queryByText(/was not found/)).not.toBeInTheDocument();
  });
});
