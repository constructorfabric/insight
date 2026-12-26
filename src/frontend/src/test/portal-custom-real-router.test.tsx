import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import { authStore } from "@/auth/auth-store";
import { makeSession } from "@/test/session";
import { routeTree } from "@/routeTree.gen";
import * as customClient from "@/api/custom-client";
import * as identityClient from "@/api/identity-client";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { setPortalShowPlanned } from "@/lib/portal/portal-store";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";

vi.mock("@/api/custom-client");
vi.mock("@/api/identity-client");
// WORKAROUND: planned sections draw a dashboard through FrontX, whose widget bundles jsdom cannot load.
vi.mock("@/components/custom/frontx-board", () => ({
  default: ({ read }: { read: { body: { widgets?: string[] } } }) => (
    <p>FrontX board of {read.body.widgets?.join(", ")}</p>
  ),
}));

const LISTING = {
  items: [
    {
      id: "engineering",
      name: "engineering",
      owner_person_id: null,
      updated_at: "2026-09-01T00:00:00Z",
      visibility: "private" as const,
      access: "ownerless" as const,
    },
  ],
  total: 1,
};

const READ = {
  name: "engineering",
  ownerPersonId: null,
  ownerName: null,
  visibility: null,
  access: "ownerless" as const,
  folders: [],
  carries: true,
};

function signedInAs({ admin }: { admin: boolean }) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: "00000000-0000-4000-8000-000000000001",
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: "org_chart",
  });
}

async function openAssistant() {
  await userEvent.click(screen.getByRole("button", { name: "Open assistant" }));
}

function renderAt(path: string) {
  const router = createRouter({
    routeTree,
    history: createMemoryHistory({ initialEntries: [path] }),
    pathParamsAllowedCharacters: PATH_PARAMS_ALLOWED_CHARACTERS,
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  );
  return { ...view, router };
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(customClient.fetchOrphanedDashboards).mockResolvedValue({
    items: [],
    total: 0,
  });
  vi.mocked(customClient.fetchOrphanedFolders).mockResolvedValue({
    items: [],
    total: 0,
  });
  window.localStorage.clear();
  setPortalShowPlanned(true);
  // WORKAROUND: jsdom implements no media queries.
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
      }) as unknown as MediaQueryList
  );
  signedInAs({ admin: true });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: [], next_cursor: null });
  authStore.setAuthenticated(makeSession({ personId: "" }));
});

afterEach(() => {
  authStore.reset();
  setPortalShowPlanned(false);
  vi.unstubAllGlobals();
});

describe("the /dashboards routes, through the real router", () => {
  it("renders the dashboard list at /dashboards, inside the portal shell", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);

    renderAt("/dashboards");

    const card = await screen.findByRole(
      "link",
      { name: "engineering" },
      { timeout: 10000 },
    );
    expect(card).toHaveAttribute("href", "/dashboards/engineering");
    expect(screen.getByRole("link", { name: /All dashboards/ })).toHaveAttribute(
      "href",
      "/dashboards",
    );
    expect(screen.getByTestId("lens-rail")).toBeInTheDocument();
  });

  it("renders a dashboard at /dashboards/$name, inside the portal shell", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: [] },
      tags: [],
    });

    renderAt("/dashboards/engineering");

    expect(
      await screen.findByRole("heading", { name: "Engineering" }, { timeout: 10000 })
    ).toBeInTheDocument();
    expect(screen.getByTestId("lens-rail")).toBeInTheDocument();
  });

  it("keeps the thread when creating a dashboard navigates to it", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Delivery", widgets: [] },
      tags: [],
    });
    vi.mocked(customClient.sendChat).mockResolvedValue({
      reply: "Built it",
      created: {
        metric: null,
        widgets: [],
        dashboard: { id: "delivery", name: "Delivery" },
      },
    });

    renderAt("/dashboards");
    await screen.findByRole("heading", { name: "Dashboards" }, { timeout: 10000 });
    await openAssistant();

    await userEvent.type(
      screen.getByTestId("chat-input"),
      "a dashboard about delivery"
    );
    await userEvent.click(screen.getByTestId("chat-send"));

    expect(
      await screen.findByRole("heading", { name: "Delivery" }, { timeout: 10000 })
    ).toBeInTheDocument();
    expect(
      screen.getByText("a dashboard about delivery")
    ).toBeInTheDocument();
    expect(screen.getByText("Built it")).toBeInTheDocument();
  });

  it("shows a widget the chat adds to the open dashboard, without a reload", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchDashboardRead)
      .mockResolvedValueOnce({
        ...READ,
        body: { title: "Engineering", widgets: [] },
        tags: [],
      })
      .mockResolvedValue({
        ...READ,
        body: { title: "Engineering", widgets: ["revenue_table"] },
        tags: [],
      });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
        {
          id: "revenue_table",
          name: "Revenue",
          body: {
            type: "table",
            metric: "revenue_per_day",
            columns: ["day", "revenue"],
          },
        },
      ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["day", "revenue"],
      rows: [["2026-09-01", 100]],
    });
    vi.mocked(customClient.sendChat).mockResolvedValue({
      reply: "Added a revenue widget",
      created: {
        metric: null,
        widgets: [{ id: "revenue_table", name: "Revenue" }],
        dashboard: null,
      },
    });

    renderAt("/dashboards/engineering");
    await screen.findByRole("heading", { name: "Engineering" }, { timeout: 10000 });
    await openAssistant();

    await userEvent.type(
      screen.getByTestId("chat-input"),
      "add revenue tracking"
    );
    await userEvent.click(screen.getByTestId("chat-send"));

    expect(
      await screen.findByText(
        "FrontX board of revenue_table",
        {},
        { timeout: 10000 }
      )
    ).toBeInTheDocument();
  });

  it("lists orphaned dashboards and folders where their live ones are, for an administrator", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchOrphanedDashboards).mockResolvedValue({
      items: [
        {
          id: "release",
          name: "Release notes",
          owner_person_id: "01900000-0000-7000-8000-0000000000e0",
          updated_at: "2026-09-01T00:00:00.000Z",
        },
      ],
      total: 1,
    });
    vi.mocked(customClient.fetchOrphanedFolders).mockResolvedValue({
      items: [
        {
          id: "handover",
          name: "Handover",
          owner_person_id: "01900000-0000-7000-8000-0000000000e0",
          updated_at: "2026-08-15T00:00:00.000Z",
        },
      ],
      total: 1,
    });

    renderAt("/dashboards");

    expect(
      await screen.findByRole(
        "heading",
        { level: 2, name: "Orphaned" },
        { timeout: 10000 },
      )
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Transfer Release notes" })
    ).toBeInTheDocument();
    expect(
      await screen.findByRole("button", { name: /Handover/ })
    ).toHaveTextContent("Orphaned");
  });

  it("opens the dashboard list to a member, without the library or the assistant", async () => {
    signedInAs({ admin: false });
    vi.mocked(customClient.fetchDashboards).mockResolvedValue({
      items: [{ ...LISTING.items[0]!, access: "viewer" as const }],
      total: 1,
    });
    vi.mocked(customClient.fetchFolders).mockResolvedValue({
      folders: [],
      unfiled: 1,
    });
    vi.mocked(customClient.fetchPins).mockResolvedValue([]);
    vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [] });

    renderAt("/dashboards");

    expect(
      await screen.findByRole("link", { name: "engineering" }, { timeout: 10000 })
    ).toHaveAttribute("href", "/dashboards/engineering");
    expect(
      within(screen.getByRole("navigation", { name: "Browse dashboards" })).getByRole(
        "link",
        { name: /Shared with me/ }
      )
    ).toBeInTheDocument();
    for (const hidden of [
      /My dashboards/,
      /^Metrics$/,
      /^Widgets$/,
      /^Datasets$/,
      /^Alerts$/,
    ]) {
      expect(
        screen.queryByRole("link", { name: hidden }),
        `should not link: ${hidden}`
      ).toBeNull();
    }
    expect(screen.queryByRole("button", { name: "New dashboard" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Open assistant" })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Collapse assistant" })
    ).toBeNull();
    expect(screen.queryByTestId("chat-input")).not.toBeInTheDocument();
  });

  it("opens a shared dashboard to a member", async () => {
    signedInAs({ admin: false });
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      access: "viewer",
      body: { title: "Engineering", widgets: [] },
      tags: [],
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([]);

    renderAt("/dashboards/engineering");

    expect(
      await screen.findByRole("heading", { name: "Engineering" }, { timeout: 10000 })
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit engineering" })).toBeNull();
  });

  it.each([
    "/dashboards/metrics",
    "/dashboards/widgets",
    "/dashboards/datasets",
    "/dashboards/alerts",
    "/dashboards/new/dashboards",
    "/dashboards/edit/dashboards/engineering",
  ])("refuses %s to a member", async (path) => {
    signedInAs({ admin: false });
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);

    renderAt(path);

    expect(
      await screen.findByText(
        "This page is open to administrators only.",
        undefined,
        { timeout: 10000 }
      )
    ).toBeInTheDocument();
    expect(customClient.fetchMetrics).not.toHaveBeenCalled();
    expect(customClient.fetchOrphanedDashboards).not.toHaveBeenCalled();
    expect(customClient.fetchDefinition).not.toHaveBeenCalled();
  });
});

describe("the portal shell, through the real router", () => {
  const PERSON = "aaaaaaaa-1111-4111-8111-111111111111";

  function withDashboards() {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue(LISTING);
    vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [], unfiled: 1 });
    vi.mocked(customClient.fetchPins).mockResolvedValue([]);
    vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [] });
  }

  it("stays mounted while the reader moves between zones", async () => {
    withDashboards();
    const { router } = renderAt("/dashboards");
    const rail = await screen.findByTestId("lens-rail", {}, { timeout: 10000 });

    await act(() =>
      router.navigate({ to: "/people/$person/team/$view", params: { person: PERSON, view: "metrics" } }),
    );
    expect(router.state.location.pathname).toBe(`/people/${PERSON}/team/metrics`);
    await act(() => router.navigate({ to: "/manage/$surface", params: { surface: "news" } }));
    expect(router.state.location.pathname).toBe("/manage/news");

    expect(screen.getByTestId("lens-rail")).toBe(rail);
  });

  it("keeps only the keys the open page reads", async () => {
    withDashboards();
    const { router } = renderAt(`/dashboards?period=quarter&scope=${PERSON}&owned=me`);
    await screen.findByTestId("lens-rail", {}, { timeout: 10000 });

    expect(router.state.location.search).toEqual({ owned: "me" });

    await act(() => router.navigate({ to: "/manage/$surface", params: { surface: "news" } }));

    expect(router.state.location.search).toEqual({});
  });

  it.each([
    ["/explore/ai/nonsense", "/explore/ai"],
    ["/home/nonsense", "/home"],
    ["/manage/identities/nonsense", "/manage/identities"],
    [`/people/${PERSON.toUpperCase()}/team`, `/people/${PERSON}/team`],
  ])("sends %s to %s", async (from, to) => {
    withDashboards();
    const { router } = renderAt(from);

    await screen.findByTestId("lens-rail", {}, { timeout: 10000 });

    expect(router.state.location.pathname).toBe(to);
  });
});
