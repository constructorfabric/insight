import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider, createMemoryHistory, createRouter } from "@tanstack/react-router";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, vi } from "vitest";

import "@/i18n";
import * as customClient from "@/api/custom-client";
import * as identityClient from "@/api/identity-client";
import type { PeopleListItem, VisibilityPolicy } from "@/api/identity-client";
import * as metricDefinitions from "@/api/metric-definitions-client";
import * as metricResults from "@/api/metric-results-client";
import * as personalMetrics from "@/api/personal-metrics-client";
import * as scoringClient from "@/api/scoring-client";
import { authStore } from "@/auth/auth-store";
import { headlineMetricKeys } from "@/lib/insight/groups";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import { DEFAULT_METRIC_KEYS } from "@/lib/portal/metrics-view";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { routeTree } from "@/routeTree.gen";
import { makeSession } from "@/test/session";

import {
  ANN_ROSTER,
  FOLDER,
  metricDefinition,
  metricResultsOf,
  rosterOf,
  scoreDetail,
  scoreList,
  scoreListOfRole,
} from "./fixtures";

export const NO_ACCESS = "You cannot open this page.";

const CLIENTS_TO_MOCK = {
  "@/api/custom-client": customClient.fetchFolders,
  "@/api/identity-client": identityClient.getMe,
  "@/api/metric-definitions-client": metricDefinitions.listMetricDefinitions,
  "@/api/metric-results-client": metricResults.queryMetricResults,
  "@/api/personal-metrics-client": personalMetrics.fetchPersonalMetrics,
  "@/api/scoring-client": scoringClient.fetchScoreList,
};

const openRouters: { state: { status: string } }[] = [];

export function installPortalPages(): void {
  for (const [client, read] of Object.entries(CLIENTS_TO_MOCK)) {
    if (!vi.isMockFunction(read)) throw new Error(`Add vi.mock("${client}") to this test file.`);
  }

  beforeEach(() => {
    vi.resetAllMocks();
    window.localStorage.clear();
    window.sessionStorage.clear();
    stubBrowser();
    answerReads();
  });

  afterEach(async () => {
    for (const router of openRouters.splice(0)) {
      await waitFor(() => expect(router.state.status).toBe("idle"));
    }
    authStore.reset();
    vi.unstubAllGlobals();
  });
}

function stubBrowser(): void {
  Element.prototype.scrollIntoView = () => {};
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
}

function answerReads(): void {
  const metricKeys = new Set([
    ...directionMetricKeys("dev"),
    ...headlineMetricKeys(),
    ...DEFAULT_METRIC_KEYS,
  ]);
  vi.mocked(metricDefinitions.listMetricDefinitions).mockResolvedValue({
    metrics: [...metricKeys].map((key) => metricDefinition(key)),
  });
  vi.mocked(metricResults.queryMetricResults).mockImplementation(metricResultsOf);
  vi.mocked(personalMetrics.fetchPersonalMetrics).mockResolvedValue([]);
  vi.mocked(personalMetrics.fetchPersonalValues).mockResolvedValue({ values: [] } as never);

  vi.mocked(scoringClient.fetchScoreList).mockImplementation(scoreListOfRole);
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());

  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [
      { id: FOLDER, name: "Platform", access: "viewer", owner_person_id: null, dashboards: 0 },
    ],
    unfiled: 0,
  } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 });
  vi.mocked(customClient.fetchPins).mockResolvedValue([]);
  vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [{ name: "Ops", dashboards: 1 }] });

  vi.mocked(identityClient.getAttention).mockResolvedValue({
    items: [],
    rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
  });
  vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
  vi.mocked(identityClient.searchAccounts).mockResolvedValue({ items: [], next_cursor: null });
  vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
}

export function signedInAs(
  personId: string,
  {
    admin = false,
    policy = "org_chart",
    roster = ANN_ROSTER,
  }: { admin?: boolean; policy?: VisibilityPolicy; roster?: PeopleListItem[] } = {},
): void {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: policy,
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: roster, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = roster.find((entry) => entry.person_id === id);
    return {
      person_id: id,
      email: found?.email ?? "reader@example.com",
      display_name: found?.display_name ?? id,
      first_name: found?.first_name ?? undefined,
      last_name: found?.last_name ?? undefined,
      username: found?.username ?? undefined,
      status: "active",
      supervisor_name: found?.manager_name,
      subordinates: [],
    };
  });

  authStore.setAuthenticated(
    makeSession({
      personId,
      email: "reader@example.com",
      roles: admin ? ["admin"] : ["user"],
    }),
  );
}

export function signedInWithNoReports(personId: string): void {
  signedInAs(personId, { roster: rosterOf(personId) });
  vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(
    scoreList({ has_reports: false, people: [] }),
  );
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail({ has_reports: false }));
}

export function accountExists(account: {
  source: string;
  source_id: string;
  account_id: string;
}): void {
  const found = { ...account, email: "dev@example.com", bound_by_operator: false };
  vi.mocked(identityClient.searchAccounts).mockResolvedValue({ items: [found], next_cursor: null });
  vi.mocked(identityClient.getAccountBinding).mockResolvedValue({ ...found, history: [] });
}

export function renderAt(
  path: string,
  queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } }),
) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({ routeTree, history });
  openRouters.push(router);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );

  return { ...view, router, history, queryClient };
}

type PageRouter = ReturnType<typeof renderAt>["router"];

export async function waitForPath(router: PageRouter, path: string): Promise<void> {
  await waitFor(() => {
    expect(router.state.location.pathname).toBe(path);
  });
}

export async function openFromMenu(zone: string, item?: string): Promise<void> {
  await userEvent.click(await screen.findByRole("button", { name: zone }));
  if (item) await userEvent.click(await screen.findByText(item));
}

export async function sectionPane() {
  return within(await screen.findByRole("navigation", { name: "Section navigation" }));
}

export async function loadedPage(testId: string) {
  await waitFor(() => {
    const page = within(screen.getByTestId(testId));
    expect(page.queryByRole("status", { name: "Loading" })).not.toBeInTheDocument();
  });
  return within(screen.getByTestId(testId));
}
