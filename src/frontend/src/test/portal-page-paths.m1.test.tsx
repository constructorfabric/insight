import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import { authStore } from "@/auth/auth-store";
import { makeSession } from "@/test/session";
import { routeTree } from "@/routeTree.gen";
import * as identityClient from "@/api/identity-client";
import * as scoringClient from "@/api/scoring-client";
import type { PeopleListItem } from "@/api/identity-client";
import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";

vi.mock("@/api/identity-client");
vi.mock("@/api/scoring-client");

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const DEV = "bbbbbbbb-2222-4222-8222-222222222222";
const EVE = "cccccccc-3333-4333-8333-333333333333";
const ZOE = "dddddddd-4444-4444-8444-444444444444";
const MISSING = "eeeeeeee-5555-4555-8555-555555555555";

function person(id: string, name: string, manager: string | null): PeopleListItem {
  return {
    person_id: id,
    display_name: name,
    first_name: name.split(" ")[0] ?? name,
    last_name: name.split(" ")[1] ?? null,
    username: name.toLowerCase().replace(" ", "."),
    email: `${name.toLowerCase().replace(" ", ".")}@example.com`,
    attributes: {},
    manager_person_id: manager,
    manager_name: manager ? "Ann Lead" : null,
  };
}

const ANN_ROSTER = [
  person(ANN, "Ann Lead", null),
  person(DEV, "Dev Report", ANN),
  person(EVE, "Eve Report", ANN),
];

function scoreList(hasReports: boolean, people: ScoreList["people"]): ScoreList {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: null,
    compare_to: null,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: hasReports,
    scored: people.length,
    median: 50,
    roles: [],
    role: null,
    pillars: [],
    people,
  };
}

function scoreRow(id: string, name: string): ScoreList["people"][number] {
  return {
    person_id: id,
    name,
    scored: true,
    score: 50,
    band: "Solid",
    rank: 1,
    delta: 0,
    main_role: null,
    is_additional: false,
    pillars: [],
  };
}

function scoreDetail(id: string, name: string, hasReports: boolean): ScoreDetail {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: null,
    compare_to: null,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: hasReports,
    winsor_low: 5,
    winsor_high: 95,
    scored: 1,
    median: 50,
    bands: [],
    roles: [],
    role: null,
    main_role: null,
    additional_roles: [],
    is_additional: false,
    person: {
      person_id: id,
      name,
      scored: true,
      score: 50,
      band: "Solid",
      rank: 1,
      main_role: null,
      is_additional: false,
      pillars: [],
      no_data: false,
      change: null,
    },
  };
}

function signedInAs(personId: string, roster: PeopleListItem[]) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: [],
    visibility_policy: "org_chart",
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: roster, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = roster.find((person) => person.person_id === id) ?? roster[0]!;
    return {
      person_id: found.person_id,
      email: found.email ?? "reader@example.com",
      display_name: found.display_name ?? found.person_id,
      first_name: found.first_name ?? undefined,
      last_name: found.last_name ?? undefined,
      username: found.username ?? undefined,
      status: "active",
      supervisor_name: found.manager_name,
      subordinates: [],
    };
  });
  authStore.setAuthenticated(makeSession({ personId, email: "reader@example.com" }));
}

function renderAt(path: string) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({ routeTree, history, pathParamsAllowedCharacters: PATH_PARAMS_ALLOWED_CHARACTERS });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { ...view, router, history };
}

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  vi.stubGlobal(
    "matchMedia",
    (query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList,
  );
});

afterEach(() => {
  authStore.reset();
  vi.unstubAllGlobals();
});

describe("Work profile paths", () => {
  it("opens a profile from the list at the person on the page, with no id of the reader", async () => {
    signedInAs(ANN, ANN_ROSTER);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(
      scoreList(true, [scoreRow(DEV, "Dev Report"), scoreRow(EVE, "Eve Report")]),
    );
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    const { router } = renderAt("/people/work-profiles");
    await userEvent.click(await screen.findByRole("button", { name: /Dev Report/ }));

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    expect(router.state.location.search).not.toHaveProperty("focus");
    expect(router.state.location.pathname).not.toContain(ANN);
  });

  it("lets the person on the link see their own profile", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", ANN)]);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(false, []));
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByRole("heading", { name: /Dev Report/ })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Home" })).not.toBeInTheDocument();
  });

  it("shows the no-access page when a peer opens another person's profile", async () => {
    signedInAs(EVE, [person(EVE, "Eve Report", ANN)]);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(false, []));

    const { router } = renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Home" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
  });

  it("uses the same no-access page for a missing person and for a person outside the team", async () => {
    signedInAs(ANN, ANN_ROSTER);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(true, [scoreRow(DEV, "Dev Report")]));

    const missing = renderAt(`/people/${MISSING}/work-profile`);
    const missingText = (await screen.findByText("You cannot open this page.")).textContent;
    missing.unmount();

    renderAt(`/people/${ZOE}/work-profile`);
    expect((await screen.findByText("You cannot open this page.")).textContent).toBe(missingText);
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
  });

  it("opens the own profile when a reader with no reports picks Work profile", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", ANN)]);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(false, []));
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    const { router } = renderAt("/home");
    await userEvent.click(await screen.findByRole("button", { name: "People" }));
    await userEvent.click(await screen.findByText("Work profile"));

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
  });

  it("sends a reader with no reports from the list path to their own profile", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", ANN)]);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(false, []));
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    const { router } = renderAt("/people/work-profiles");

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    expect(await screen.findByRole("heading", { name: /Dev Report/ })).toBeInTheDocument();
  });

  it("opens the Work profile list with no person id", async () => {
    signedInAs(ANN, ANN_ROSTER);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(
      scoreList(true, [scoreRow(DEV, "Dev Report")]),
    );

    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/work-profiles");
    expect(router.state.location.pathname).not.toContain(ANN);
  });

  it("sends an old Work profile list link of a lead to the list and replaces the history entry", async () => {
    signedInAs(ANN, ANN_ROSTER);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(
      scoreList(true, [scoreRow(DEV, "Dev Report")]),
    );

    const { router, history } = renderAt(`/people/${ANN}/team/score?scope=${ANN}&period=quarter`);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).not.toHaveProperty("scope");
    });
    expect(router.state.location.search).not.toHaveProperty("period");
    expect(history.length).toBe(1);
  });

  it("sends an old Work profile link with focus to that person's profile", async () => {
    signedInAs(ANN, ANN_ROSTER);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(true, [scoreRow(DEV, "Dev Report")]));
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    const { router, history } = renderAt(`/people/${ANN}/team/score?scope=${ANN}&focus=${DEV}`);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    expect(history.length).toBe(1);
  });

  it("sends an old list link of a reader with no reports to their own profile", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", ANN)]);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList(false, []));
    vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail(DEV, "Dev Report", false));

    const { router } = renderAt(`/people/${DEV}/team/score?scope=${DEV}`);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
  });
});
