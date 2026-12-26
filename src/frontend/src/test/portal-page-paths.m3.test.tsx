import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { render, screen, waitFor } from "@testing-library/react";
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
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import {
  decodePathValue,
  encodePathValue,
  PATH_PARAMS_ALLOWED_CHARACTERS,
} from "@/lib/portal/path-value";
import type { MetricResultsRequest } from "@/api/metric-results-client";

vi.mock("@/api/identity-client");
vi.mock("@/api/custom-client");
vi.mock("@/api/metric-results-client");
vi.mock("@tanstack/react-virtual", async () =>
  (await import("@/test/identity-workbench")).virtualizerMock(),
);
vi.mock("@/api/metric-definitions-client", () => ({
  listMetricDefinitions: vi.fn(async () => ({ metrics: [] })),
}));
vi.mock("@/api/personal-metrics-client", () => ({
  fetchPersonalMetrics: vi.fn(async () => []),
  fetchPersonalValues: vi.fn(async () => ({ values: [] })),
}));

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const DEV = "cccccccc-3333-4333-8333-333333333333";
const FOLDER = "f1";
const ACCOUNT = {
  source: "github",
  source_id: "host",
  account_id: "acme/web",
};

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

const ANN_ROSTER = [person(ANN, "Ann Lead", null), person(DEV, "Dev Report", ANN)];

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
  Element.prototype.scrollIntoView = function scrollIntoView() {};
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
        ...metric.views.flatMap((view) =>
          view.view === "rollup"
            ? [
                {
                  view: "rollup" as const,
                  dimensions: view.dimensions,
                  values: [
                    {
                      dimensions: [
                        { key: "repository", value: "acme/web.api", label: "acme/web.api" },
                      ],
                      value: 4,
                      contributing_entity_count: 1,
                    },
                    {
                      dimensions: [{ key: "repository", value: "acme/docs", label: "acme/docs" }],
                      value: 2,
                      contributing_entity_count: 1,
                    },
                  ],
                },
              ]
            : [],
        ),
      ],
    })),
  }));
  vi.mocked(personalMetrics.fetchPersonalMetrics).mockResolvedValue([]);
  vi.mocked(personalMetrics.fetchPersonalValues).mockResolvedValue({ values: [] } as never);
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [
      {
        id: FOLDER,
        name: "Platform",
        access: "viewer",
        owner_person_id: null,
      },
    ],
  } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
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

describe("Repository, identities and folder paths", () => {
  it("opens a repository whose name has a slash, a reload and Back", async () => {
    signedInAs(ANN);
    const first = renderAt("/explore/dev/repositories/acme/web.api");

    expect(await screen.findByRole("heading", { name: "acme/web.api" })).toBeInTheDocument();
    expect(first.router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");
    first.unmount();

    const reloaded = renderAt("/explore/dev/repositories/acme/web.api");
    expect(await screen.findByRole("heading", { name: "acme/web.api" })).toBeInTheDocument();
    expect(reloaded.router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");

    reloaded.history.push("/explore/dev/repositories");
    await waitFor(() => {
      expect(reloaded.router.state.location.pathname).toBe("/explore/dev/repositories");
    });
    reloaded.history.back();
    await waitFor(() => {
      expect(reloaded.router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");
    });
    expect(await screen.findByRole("heading", { name: "acme/web.api" })).toBeInTheDocument();
  });

  it("opens a ranked repository from the repositories lens", async () => {
    signedInAs(ANN);
    const { default: userEvent } = await import("@testing-library/user-event");
    const { router } = renderAt("/explore/dev/repositories?period=quarter");

    expect(await screen.findByText("Repositories · ranked by PRs merged · 2 repositories")).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: "acme/web.api" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");
    });
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
    expect(await screen.findByRole("heading", { name: "acme/web.api" })).toBeInTheDocument();
  });

  it("opens one identity account from its path", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({
      items: [
        {
          ...ACCOUNT,
          email: "dev@example.com",
          bound_by_operator: false,
        },
      ],
      next_cursor: null,
    });
    vi.mocked(identityClient.getAccountBinding).mockResolvedValue({
      ...ACCOUNT,
      email: "dev@example.com",
      bound_by_operator: false,
      history: [],
    } as never);
    const key = accountKey(ACCOUNT);
    const { router } = renderAt(`/manage/identities/accounts/${encodeURIComponent(key).replaceAll("%2F", "/")}`);

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    expect(router.state.location.pathname).toContain("/manage/identities/accounts/");
    expect(router.state.location.search).not.toHaveProperty("acct");
  });

  it("keeps find and src when an identity account opens", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({
      items: [{ ...ACCOUNT, email: "dev@example.com", bound_by_operator: false }],
      next_cursor: null,
    });
    vi.mocked(identityClient.getAccountBinding).mockResolvedValue({
      ...ACCOUNT,
      email: "dev@example.com",
      bound_by_operator: false,
      history: [],
    } as never);
    const { router } = renderAt("/manage/identities/find?find=dev&src=github&kind=no_match");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    const { default: userEvent } = await import("@testing-library/user-event");
    await userEvent.click(await screen.findByRole("button", { name: /^dev@example.com/ }));
    await waitFor(() => {
      expect(router.state.location.pathname).toContain("/manage/identities/accounts/");
    });
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({
      find: "dev",
      src: "github",
    });
    expect(router.state.location.search).not.toHaveProperty("kind");
  });

  it("opens a dashboard folder from its path", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByRole("heading", { name: "Platform" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/dashboards/folders/${FOLDER}`);
  });

  it("shows the no-access page for a folder the reader cannot see", async () => {
    signedInAs(DEV);
    vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [] } as never);
    renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
  });

  it("shows the no-access page when a person who is not an administrator opens Manage", async () => {
    signedInAs(DEV);
    const { router } = renderAt("/manage/identities");

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/manage/identities");
  });

  it("sends an old repository link to the repository path", async () => {
    signedInAs(ANN);
    const { router, history } = renderAt("/explore/dev/repositories?repo=acme/web.api");

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");
    });
    expect(history.length).toBe(1);
  });

  it("opens, reloads and goes Back on a repository and an account with reserved characters", async () => {
    signedInAs(ANN, true);
    const repo = "acme/web:api.v1 100%";
    const account = {
      source: "github",
      source_id: "host:1",
      account_id: "acme/web:api.v1 100%",
    };
    const repoPath = `/explore/dev/repositories/${encodePathValue(repo)}`;
    const firstRepo = renderAt(repoPath);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    firstRepo.unmount();

    const reloadedRepo = renderAt(repoPath);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    reloadedRepo.history.push("/explore/dev/repositories");
    await waitFor(() => {
      expect(reloadedRepo.router.state.location.pathname).toBe("/explore/dev/repositories");
    });
    reloadedRepo.history.back();
    await waitFor(() => {
      expect(decodePathValue(reloadedRepo.router.state.location.pathname)).toBe(
        `/explore/dev/repositories/${repo}`,
      );
    });
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    reloadedRepo.unmount();

    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({
      items: [{ ...account, email: "dev@example.com", bound_by_operator: false }],
      next_cursor: null,
    });
    vi.mocked(identityClient.getAccountBinding).mockResolvedValue({
      ...account,
      email: "dev@example.com",
      bound_by_operator: false,
      history: [],
    } as never);
    const accountPath = `/manage/identities/accounts/${encodePathValue(accountKey(account))}`;
    const firstAccount = renderAt(accountPath);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    firstAccount.unmount();

    const reloadedAccount = renderAt(accountPath);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    reloadedAccount.history.push("/manage/identities/find");
    await waitFor(() => {
      expect(reloadedAccount.router.state.location.pathname).toBe("/manage/identities/find");
    });
    reloadedAccount.history.back();
    await waitFor(() => {
      expect(decodePathValue(reloadedAccount.router.state.location.pathname)).toBe(
        decodePathValue(accountPath),
      );
    });
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
  });

  it("updates the find input and list when the URL find text changes", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.searchAccounts).mockImplementation(async (q: string) => ({
      items: [
        { source: "github", source_id: "host", account_id: "alice", email: "alice@example.com", bound_by_operator: false },
        { source: "github", source_id: "host", account_id: "bob", email: "bob@example.com", bound_by_operator: false },
      ].filter((item) => !q || item.email.includes(q.toLowerCase())),
      next_cursor: null,
    }));
    vi.mocked(identityClient.listPeople).mockImplementation(async (page) => {
      const items = [
        person(ANN, "Ann Lead", null),
        person(DEV, "Alice Example", ANN),
        person("eeeeeeee-5555-4555-8555-555555555555", "Bob Example", ANN),
      ].filter((entry) => !page?.q || (entry.display_name ?? "").toLowerCase().includes(page.q.toLowerCase()));
      return { items, next_cursor: null };
    });
    const { history } = renderAt("/manage/identities/find?find=Alice");

    expect(await screen.findByRole("searchbox", { name: /Search people and accounts/ })).toHaveValue("Alice");
    expect(await screen.findByText("Alice Example")).toBeInTheDocument();
    expect(screen.queryByText("Bob Example")).not.toBeInTheDocument();

    history.push("/manage/identities/find?find=Bob");
    await waitFor(() => {
      expect(screen.getByRole("searchbox", { name: /Search people and accounts/ })).toHaveValue("Bob");
    });
    expect(await screen.findByText("Bob Example")).toBeInTheDocument();
    expect(screen.queryByText("Alice Example")).not.toBeInTheDocument();
  });

  it("returns from an opened identity row to the list with Back", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({
      items: [{ ...ACCOUNT, email: "dev@example.com", bound_by_operator: false }],
      next_cursor: null,
    });
    vi.mocked(identityClient.getAccountBinding).mockResolvedValue({
      ...ACCOUNT,
      email: "dev@example.com",
      bound_by_operator: false,
      history: [],
    } as never);
    const { default: userEvent } = await import("@testing-library/user-event");
    const { router, history } = renderAt("/manage/identities/find");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: /^dev@example.com/ }));
    await waitFor(() => {
      expect(router.state.location.pathname).toContain("/manage/identities/accounts/");
    });
    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/manage/identities/find");
    });
    expect(await screen.findByRole("button", { name: /^dev@example.com/ })).toBeInTheDocument();
  });

  it.each([
    { from: "/manage/identities/accounts", to: "/manage/identities/find" },
    { from: "/manage/identities/people", to: "/manage/identities/find" },
    { from: "/manage/identities/review", to: "/manage/identities" },
  ])("keeps $from on the list when it has no key", async ({ from, to }) => {
    signedInAs(ANN, true);
    const { router, history } = renderAt(from);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(to);
    });
    expect(history.length).toBe(1);
  });

});
