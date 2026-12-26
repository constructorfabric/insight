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
import type { PeopleListItem } from "@/api/identity-client";
import * as customClient from "@/api/custom-client";
import * as metricResults from "@/api/metric-results-client";
import * as metricDefinitions from "@/api/metric-definitions-client";
import * as personalMetrics from "@/api/personal-metrics-client";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";
import { rememberChoice } from "@/lib/portal/portal-choices";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";

vi.mock("@/api/identity-client");
vi.mock("@/api/custom-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/metric-definitions-client", () => ({
  listMetricDefinitions: vi.fn(async () => ({ metrics: [] })),
}));
vi.mock("@/api/personal-metrics-client", () => ({
  fetchPersonalMetrics: vi.fn(async () => []),
  fetchPersonalValues: vi.fn(async () => ({ values: [] })),
}));
vi.mock("@/components/custom/frontx-board", () => ({
  default: () => <p>FrontX board</p>,
}));

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";
const DEV = "cccccccc-3333-4333-8333-333333333333";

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
    manager_name: manager === ANN ? "Ann Lead" : manager === BOB ? "Bob Lead" : null,
  };
}

const ANN_ROSTER = [
  person(ANN, "Ann Lead", null),
  person(BOB, "Bob Lead", ANN),
  person(DEV, "Dev Report", BOB),
];

function signedInAs(personId: string, admin = false) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: "org_chart",
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: ANN_ROSTER, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = ANN_ROSTER.find((entry) => entry.person_id === id) ?? ANN_ROSTER[0]!;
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
  authStore.setAuthenticated(
    makeSession({
      personId,
      email: "reader@example.com",
      roles: admin ? ["admin"] : ["user"],
    }),
  );
}

function renderAt(path: string) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({ routeTree, history });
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
  window.sessionStorage.clear();
  const keys = directionMetricKeys("dev");
  vi.mocked(metricDefinitions.listMetricDefinitions).mockResolvedValue({
    metrics: keys.map((metric_key) => ({
      metric_key,
      entity_type: "person",
      label: metric_key,
      short_label: null,
      description: null,
      explanation: null,
      unit: null,
      format: "integer",
      direction: "higher_is_better",
      dimensions: ["repository"],
      is_enabled: true,
      schema_status: "ok",
      schema_error_code: null,
      first_observed_date: "2026-01-01",
      last_observed_date: "2026-12-01",
    })),
  });
  vi.mocked(metricResults.queryMetricResults).mockImplementation(async (body: MetricResultsRequest) => ({
    metrics: body.metrics.map((metric) => ({
      metric_key: metric.metric_key,
      label: metric.metric_key,
      unit: null,
      format: "integer" as const,
      direction: "higher_is_better" as const,
      computation: "sum" as const,
      views: [
        {
          view: "period" as const,
          values: (body.entity.type === "person" ? body.entity.ids : []).map((entity_id) => ({
            entity_id,
            value: 4,
          })),
        },
      ],
    })),
  }));
  vi.mocked(personalMetrics.fetchPersonalMetrics).mockResolvedValue([]);
  vi.mocked(personalMetrics.fetchPersonalValues).mockResolvedValue({ values: [] } as never);
  vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [], unfiled: 0 } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchPins).mockResolvedValue([]);
  vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [] } as never);
  vi.mocked(customClient.fetchOrphanedDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchOrphanedFolders).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
    columns: ["author"],
    rows: [["ada"]],
  });
  vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
    name: "engineering",
    tags: [],
    ownerPersonId: null,
    ownerName: null,
    visibility: null,
    access: "ownerless",
    folders: [],
    carries: true,
    body: { title: "Engineering", widgets: ["w1", "w2"] },
  } as never);
  vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
    { id: "w1", name: "Authors", body: { type: "table", metric: "m", columns: ["author"] } },
    { id: "w2", name: "Lines", body: { type: "table", metric: "m", columns: ["lines"] } },
  ] as never);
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

afterEach(async () => {
  authStore.reset();
  vi.unstubAllGlobals();
  await Promise.resolve();
});

describe("remaining review fixes", () => {
  it("keeps independent sort and search of each dashboard table in the URL", async () => {
    signedInAs(ANN, true);
    const { router } = renderAt(
      "/dashboards/engineering?sort.w1=author&sort.w2=-lines&q.w1=ada&q.w2=web",
    );

    expect(await screen.findByRole("heading", { name: "Engineering" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({
      "sort.w1": "author",
      "sort.w2": "-lines",
      "q.w1": "ada",
      "q.w2": "web",
    });
  });

  it("waits for the roster, then opens Explore on the stored team after a menu click", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    let release: (() => void) | undefined;
    const pending = new Promise<{ items: PeopleListItem[]; next_cursor: null }>((resolve) => {
      release = () => resolve({ items: ANN_ROSTER, next_cursor: null });
    });
    vi.mocked(identityClient.listPeople).mockImplementation(() => pending);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "Explore" }));
    expect(router.state.location.pathname).toBe("/home");
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    release?.();
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ scope: BOB });
  });

  it("opens People on the stored team after a menu click that waited for the roster", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    let release: (() => void) | undefined;
    const pending = new Promise<{ items: PeopleListItem[]; next_cursor: null }>((resolve) => {
      release = () => resolve({ items: ANN_ROSTER, next_cursor: null });
    });
    vi.mocked(identityClient.listPeople).mockImplementation(() => pending);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}`);

    await user.click(await screen.findByText("My team"));
    expect(router.state.location.pathname).toBe(`/people/${ANN}`);
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    release?.();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("redirects the spec legacy identity links", async () => {
    signedInAs(ANN, true);
    const ACCOUNT = { source: "github", source_id: "host", account_id: "acme/web" };
    const key = accountKey(ACCOUNT);
    const account = renderAt(`/manage/identities/find?acct=${encodeURIComponent(key)}`);
    await waitFor(() => {
      expect(account.router.state.location.pathname).toBe(
        `/manage/identities/accounts/${encodePathValue(key)}`,
      );
    });
    account.unmount();

    const review = renderAt(`/manage/identities?acct=${encodeURIComponent(key)}`);
    await waitFor(() => {
      expect(review.router.state.location.pathname).toBe(
        `/manage/identities/review/${encodePathValue(key)}`,
      );
    });
  });
});
