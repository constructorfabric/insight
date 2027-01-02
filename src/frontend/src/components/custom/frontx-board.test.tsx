import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import * as Sentry from "@sentry/react";
import { toast } from "@gears-frontx/ui-kit";
import {
  CellFrame,
  type CellAction,
  type CellActionTarget,
  type DashboardHost,
  type DashboardRootOptions,
  type FailureReport,
  type FrameTexts,
  type MarkPick,
} from "@gears-frontx/frontx-dashboard-root";
import type {
  Dashboard as FrontxDashboard,
  DashboardRequest,
} from "@gears-frontx/frontx-dashboard-root/contract";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  dashboardWidgetPath,
  type DashboardRead,
  type DashboardWidget,
} from "@/api/custom-client";
import FrontxBoard from "@/components/custom/frontx-board";
import { dashboardReadQuery } from "@/queries/custom";
import { queryClient } from "@/query-client";
import { wrapper } from "@/test/alerts";
import { toastsOf } from "@/test/toast";

vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: vi.fn() },
}));

interface MockRoot {
  host: DashboardHost;
  options: Omit<DashboardRootOptions, "host">;
}

const fx = vi.hoisted(() => ({
  drawnRoot: undefined as MockRoot | undefined,
  refreshes: 0,
  onFailure: undefined as ((report: FailureReport) => void) | undefined,
  cellActions: undefined as
    ((target: CellActionTarget) => readonly CellAction[]) | undefined,
  texts: undefined as { frame?: Partial<FrameTexts> } | undefined,
  onMarkPick: undefined as ((pick: MarkPick) => void) | undefined,
  parts: [{ types: [{ $id: "part" }], instances: [] }],
}));

const role = vi.hoisted(() => ({ isAdmin: true }));
vi.mock("@/queries/identity-me", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-me")>()),
  useIsAdmin: () => ({
    isAdmin: role.isAdmin,
    isPending: false,
    isError: false,
    retry: () => {},
  }),
}));

vi.mock("@sentry/react", () => ({ captureMessage: vi.fn() }));

vi.mock("@gears-frontx/frontx-dashboard-root", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@gears-frontx/frontx-dashboard-root")
  >()),
  DashboardRoot: class implements MockRoot {
    host: DashboardHost;
    options: Omit<DashboardRootOptions, "host">;
    constructor({ host, ...options }: DashboardRootOptions) {
      this.host = host;
      this.options = options;
    }
    refresh() {
      fx.refreshes += 1;
      return Promise.resolve({ ok: true });
    }
    release() {
      return Promise.resolve();
    }
  },
  Dashboard: (props: {
    root: MockRoot;
    dashboardId: string;
    theme: string;
    variables: Record<string, string>;
    overlayContainer: HTMLElement;
    onFailure?: (report: FailureReport) => void;
    cellActions?: (target: CellActionTarget) => readonly CellAction[];
    texts?: { frame?: Partial<FrameTexts> };
    onMarkPick?: (pick: MarkPick) => void;
  }) => {
    fx.drawnRoot = props.root;
    fx.onFailure = props.onFailure;
    fx.cellActions = props.cellActions;
    fx.texts = props.texts;
    fx.onMarkPick = props.onMarkPick;
    return (
      <div
        data-testid="frontx-dashboard"
        data-dashboard={props.dashboardId}
        data-theme={props.theme}
        data-range={props.variables.range ?? ""}
        data-overlay={props.overlayContainer === document.body ? "body" : ""}
      />
    );
  },
  loadWidgetParts: vi.fn(async () => fx.parts),
}));

const fetchWithAuth = vi.hoisted(() => vi.fn());
vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth }));

const WIDGETS: DashboardWidget[] = [
  {
    id: "w1",
    name: "Deploys",
    body: { type: "line", metric: "m", x: "bucket", y: "deploys" },
    clock: { field: "day", from: "metric" },
  },
];

const READ: DashboardRead = {
  name: "Board",
  body: { title: "Board", items: [{ widget: "w1" }], time_ranges: ["P7D"] },
  tags: [],
  ownerPersonId: null,
  ownerName: null,
  access: "viewer",
  visibility: null,
  folders: [],
  carries: false,
};

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

beforeEach(() => {
  fetchWithAuth.mockReset();
  fetchWithAuth.mockImplementation(async (_url: string, init?: RequestInit) =>
    init?.method === "POST"
      ? json({ columns: ["bucket", "deploys"], rows: [["2026-10-01", 3]] })
      : json({ items: WIDGETS })
  );
});

afterEach(() => {
  delete document.documentElement.dataset.theme;
  queryClient.clear();
  role.isAdmin = true;
  vi.mocked(Sentry.captureMessage).mockClear();
  vi.mocked(toast.add).mockClear();
});

const runPath = (board: string) => `${dashboardWidgetPath(board, "w1")}/run`;

const runs = () =>
  fetchWithAuth.mock.calls.filter(([, init]) => init?.method === "POST");

async function hostOf(
  board: string,
  read = READ,
  range?: string
): Promise<DashboardHost> {
  render(<FrontxBoard id={board} read={read} range={range} />, {
    wrapper,
  });
  await screen.findByTestId("frontx-dashboard");
  return fx.drawnRoot!.host;
}

const WITH_PROSE: DashboardRead = {
  ...READ,
  body: {
    title: "Board",
    items: [{ heading: "Delivery" }, { text: "Some words" }, { widget: "w1" }],
  },
};

// WORKAROUND: FrontX types a served instance loosely, and the board puts its dashboard first.
async function shownDashboard(host: DashboardHost): Promise<FrontxDashboard> {
  const answer = await host.loadFile(new AbortController().signal);
  const [file] = [answer].flat();
  return file.instances[0] as unknown as FrontxDashboard;
}

function actionsOf(
  dashboard: FrontxDashboard,
  widgetId: string,
  role: CellActionTarget["role"] = "cell"
): readonly CellAction[] {
  return (
    fx.cellActions?.({
      dashboardId: dashboard.id,
      widgetId,
      role,
      state: "shown",
    }) ?? []
  );
}

// WORKAROUND: the React Compiler keeps a FrontX cell's actions until cellActions changes. The mocked Dashboard is not compiled, so this helper keeps them the same way.
const held = new WeakMap<object, Map<string, readonly CellAction[]>>();

function heldLabelsOf(
  dashboard: FrontxDashboard,
  widgetId: string,
  role: CellActionTarget["role"] = "cell"
): string[] {
  const ask = fx.cellActions;
  if (!ask) return [];
  const byTarget = held.get(ask) ?? new Map<string, readonly CellAction[]>();
  held.set(ask, byTarget);
  const target = `${role} ${widgetId}`;
  if (!byTarget.has(target)) {
    byTarget.set(
      target,
      ask({ dashboardId: dashboard.id, widgetId, role, state: "shown" })
    );
  }
  return byTarget.get(target)!.map((action) => action.label);
}

describe("FrontxBoard", () => {
  it("draws the board with the page theme and the selected range, and follows a theme switch", async () => {
    render(<FrontxBoard id="board-b" read={READ} range="P7D" />, { wrapper });

    const dashboard = await screen.findByTestId("frontx-dashboard");
    expect(dashboard).toHaveAttribute("data-theme", "light");
    expect(dashboard).toHaveAttribute("data-range", "P7D");
    expect(dashboard).toHaveAttribute("data-overlay", "body");
    expect(dashboard.dataset.dashboard).toMatch(
      /^gts\.frontx\.dashboard\.dashboard\.dashboard\.v1~/
    );

    document.documentElement.dataset.theme = "dark";
    await waitFor(() =>
      expect(dashboard).toHaveAttribute("data-theme", "dark")
    );
  });

  it("answers a widget run with each column's position, its distinct values and the rows a table shows", async () => {
    const host = await hostOf("board-d");

    const answer = await host.request(
      {
        method: "POST",
        path: runPath("board-d"),
        body: { bucket: true, range: "P7D" },
      },
      new AbortController().signal
    );

    expect(runs()).toEqual([
      [
        runPath("board-d"),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ bucket: true, range: "P7D" }),
        },
      ],
    ]);
    expect(answer).toEqual({
      columns: ["bucket", "deploys"],
      rows: [["2026-10-01", 3]],
      at: { bucket: 0, deploys: 1 },
      distinct: { bucket: ["2026-10-01"], deploys: [3] },
      seriesGrid: [],
      shownRows: [[{ text: "1 Oct 2026", value: "2026-10-01" }, 3]],
      xOrder: [],
      yOrder: [],
      grain: "day",
    });
  });

  it("answers a run the page already holds without running it again", async () => {
    const host = await hostOf("board-h");
    const request = {
      method: "POST" as const,
      path: runPath("board-h"),
      body: { bucket: true, range: "P7D" },
    };

    const first = await host.request(request, new AbortController().signal);
    const again = await host.request(request, new AbortController().signal);
    await host.request(
      { ...request, body: { bucket: true, range: "P30D" } },
      new AbortController().signal
    );

    expect(again).toEqual(first);
    expect(runs()).toHaveLength(2);
  });

  it("runs a widget without a body when the board has no periods", async () => {
    const host = await hostOf("board-p");

    await host.request(
      { method: "POST", path: runPath("board-p") },
      new AbortController().signal
    );

    expect(runs()).toEqual([[runPath("board-p"), { method: "POST" }]]);
  });

  it("refuses a run that the shown board does not hold", async () => {
    const host = await hostOf("board-r");

    await expect(
      host.request(
        { method: "POST", path: runPath("another-board") },
        new AbortController().signal
      )
    ).rejects.toThrow();
    expect(runs()).toEqual([]);
  });

  it("serves the board file followed by the widget parts", async () => {
    const host = await hostOf("board-e");

    const file = await host.loadFile(new AbortController().signal);

    expect(file).toEqual([
      { types: [], instances: [expect.objectContaining({ title: "Board" })] },
      ...fx.parts,
    ]);
  });

  it("runs a refused widget once more, and then rejects", async () => {
    const host = await hostOf("board-f");
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) =>
        init?.method === "POST"
          ? json({ detail: "busy" }, 429)
          : json({ items: WIDGETS })
    );

    await expect(
      host.request(
        { method: "POST", path: runPath("board-f") },
        new AbortController().signal
      )
    ).rejects.toMatchObject({ status: 429 });
    expect(runs()).toHaveLength(2);
  });

  it("answers a run that succeeds on its second try", async () => {
    const host = await hostOf("board-s");
    fetchWithAuth.mockResolvedValueOnce(json({ detail: "down" }, 500));

    await expect(
      host.request(
        { method: "POST", path: runPath("board-s") },
        new AbortController().signal
      )
    ).resolves.toMatchObject({ rows: [["2026-10-01", 3]] });
    expect(runs()).toHaveLength(2);
  });

  it("gives an admin a Details action with the table icon on a widget cell and its larger view, which opens the widget's drilldown", async () => {
    const dashboard = await shownDashboard(await hostOf("board-a", WITH_PROSE));
    const [, , cell] = dashboard.layout.cells;

    const onCell = actionsOf(dashboard, cell.widget.id);
    const onLarger = actionsOf(dashboard, cell.larger_view!.id, "larger_view");

    expect(onCell.map((action) => action.label)).toEqual(["Details"]);
    expect(onLarger.map((action) => action.label)).toEqual(["Details"]);
    const icons = render(
      <>
        {onCell[0].icon}
        {onLarger[0].icon}
      </>
    ).container;
    expect(icons.querySelectorAll(".lucide-table-2")).toHaveLength(2);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    act(() => onLarger[0].onSelect());
    expect(
      await screen.findByRole("dialog", { name: "Deploys" })
    ).toBeInTheDocument();
  });

  it("offers no Details and no click on a mark for a widget whose metric has no records of its own", async () => {
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) =>
        init?.method === "POST"
          ? json({ columns: ["bucket", "deploys"], rows: [["2026-10-01", 3]] })
          : json({ items: [{ ...WIDGETS[0], records: false }] })
    );
    const dashboard = await shownDashboard(await hostOf("board-r"));
    const [cell] = dashboard.layout.cells;

    expect(actionsOf(dashboard, cell.widget.id)).toEqual([]);
    expect(actionsOf(dashboard, cell.larger_view!.id, "larger_view")).toEqual(
      []
    );
    expect(cell.widget.render).not.toHaveProperty("drill_down");
  });

  it("hides Details on a widget cell and its larger view while the warehouse refuses its run as busy, and shows it again when the run starts once more", async () => {
    const host = await hostOf("board-b", READ, "P7D");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    const larger = cell.larger_view!.id;
    const { request } = cell.widget.data as { request: DashboardRequest };
    const run = () =>
      host.request(
        { ...request, body: { ...(request.body as object), range: "P7D" } },
        new AbortController().signal
      );
    expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual(["Details"]);
    expect(heldLabelsOf(dashboard, larger, "larger_view")).toEqual(["Details"]);
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) =>
        init?.method === "POST"
          ? json({ detail: "busy" }, 429)
          : json({ items: WIDGETS })
    );

    await expect(run()).rejects.toMatchObject({ status: 429 });
    await waitFor(() =>
      expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual([])
    );
    expect(heldLabelsOf(dashboard, larger, "larger_view")).toEqual([]);

    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) =>
        init?.method === "POST"
          ? json({ columns: ["bucket", "deploys"], rows: [["2026-10-01", 3]] })
          : json({ items: WIDGETS })
    );
    const retried = run();
    await waitFor(() =>
      expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual(["Details"])
    );
    await retried;
    expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual(["Details"]);
    expect(heldLabelsOf(dashboard, larger, "larger_view")).toEqual(["Details"]);
  });

  it("keeps Details on a widget cell whose run failed for another reason", async () => {
    const host = await hostOf("board-e");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) =>
        init?.method === "POST"
          ? json({ detail: "down" }, 500)
          : json({ items: WIDGETS })
    );

    await expect(
      host.request(
        { method: "POST", path: runPath("board-e") },
        new AbortController().signal
      )
    ).rejects.toMatchObject({ status: 500 });
    expect(
      actionsOf(dashboard, cell.widget.id).map((action) => action.label)
    ).toEqual(["Details"]);
  });

  it.each([
    [true, "The metric could not be run."],
    [false, undefined],
  ])(
    "shows the current renderer's text for each failure kind, for an admin %s",
    async (admin, request) => {
      role.isAdmin = admin;
      await hostOf(`board-texts-${admin}`);

      expect(fx.texts?.frame?.cannotBeShown).toBe(
        "This widget couldn't be loaded."
      );
      expect(fx.texts?.frame?.cannotBeShownFor).toEqual({
        ...(request ? { request, request_refused: request } : {}),
        transform: "Couldn't draw this widget.",
        data: "Couldn't draw this widget.",
        render_widget: "Couldn't draw this widget.",
      });
    }
  );

  it("gives no action on a heading or a text cell", async () => {
    const dashboard = await shownDashboard(await hostOf("board-t", WITH_PROSE));
    const [heading, text] = dashboard.layout.cells;

    expect(actionsOf(dashboard, heading.widget.id)).toEqual([]);
    expect(actionsOf(dashboard, text.widget.id)).toEqual([]);
  });

  it("gives a viewer who is not an admin the Details action on a widget cell and its larger view, which opens the widget's drilldown", async () => {
    role.isAdmin = false;
    const dashboard = await shownDashboard(
      await hostOf("board-v", { ...READ, access: "viewer" })
    );
    const [cell] = dashboard.layout.cells;

    const onCell = actionsOf(dashboard, cell.widget.id);
    const onLarger = actionsOf(dashboard, cell.larger_view!.id, "larger_view");

    expect(onCell.map((action) => action.label)).toEqual(["Details"]);
    expect(onLarger.map((action) => action.label)).toEqual(["Details"]);
    act(() => onCell[0].onSelect());
    expect(
      await screen.findByRole("dialog", { name: "Deploys" })
    ).toBeInTheDocument();
  });

  it("opens the drilldown of a mark an admin picks, narrowed by the service to the rows behind it", async () => {
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (url.endsWith("/drilldown")) {
          const { point } = JSON.parse(String(init?.body)) as {
            point?: { x?: string };
          };
          const rows = [
            { values: { bucket: "2026-10-01", deploys: 3 } },
            { values: { bucket: "2026-10-02", deploys: 5 } },
          ];
          return json({
            selection: {
              metric: "m",
              sort: { key: "bucket", direction: "asc" },
              point,
            },
            columns: ["bucket", "deploys"].map((key) => ({
              key,
              label: key,
              type: key === "bucket" ? "date" : "number",
              sortable: true,
              percent: false,
              exact: false,
            })),
            rows: rows.filter(
              ({ values }) =>
                point?.x === undefined || values.bucket === point.x
            ),
            next_cursor: null,
          });
        }
        if (init?.method === "POST") {
          return json({
            columns: ["bucket", "deploys"],
            rows: [
              ["2026-10-01", 3],
              ["2026-10-02", 5],
            ],
          });
        }
        if (url.includes("/metrics/")) {
          return json({
            name: "m",
            body: { table: "t", fields: [] },
            clock: { field: "day", from: "metric" },
          });
        }
        return json({ items: WIDGETS });
      }
    );
    const host = await hostOf("board-p", READ, "P7D");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    const { request } = cell.widget.data as { request: DashboardRequest };
    const answer = await host.request(
      { ...request, body: { ...(request.body as object), range: "P7D" } },
      new AbortController().signal
    );
    queryClient.clear();

    expect(cell.widget.render).toMatchObject({ drill_down: "host" });
    act(() =>
      fx.onMarkPick?.({
        dashboardId: dashboard.id,
        widgetId: cell.widget.id,
        role: "cell",
        mark: { row: 1, series: 0 },
        answer,
      })
    );

    const dialog = await screen.findByRole("dialog", { name: "Deploys" });
    expect(
      await within(dialog).findByText("Rows where Date is 2026-10-02")
    ).toBeInTheDocument();
    const drilled = fetchWithAuth.mock.calls.find(([url]) =>
      String(url).endsWith("/drilldown")
    );
    expect(JSON.parse(String(drilled?.[1]?.body))).toMatchObject({
      range: "P7D",
      point: { x: "2026-10-02" },
    });
    // INVARIANT: ARIA counts the header as row 1, so one row behind the mark is a count of 2.
    expect(within(dialog).getByRole("table")).toHaveAttribute(
      "aria-rowcount",
      "2"
    );
  });

  it("opens all rows of a mark whose drawn answer it does not hold, and says so", async () => {
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (url.endsWith("/drilldown")) {
          return json({
            selection: {
              metric: "m",
              sort: { key: "bucket", direction: "asc" },
            },
            columns: [],
            rows: [],
            next_cursor: null,
          });
        }
        if (url.includes("/metrics/")) {
          return json({ name: "m", body: { table: "t", fields: [] } });
        }
        return init?.method === "POST"
          ? json({ columns: ["bucket", "deploys"], rows: [["2026-10-01", 3]] })
          : json({ items: WIDGETS });
      }
    );
    const dashboard = await shownDashboard(await hostOf("board-u"));
    const [cell] = dashboard.layout.cells;

    act(() =>
      fx.onMarkPick?.({
        dashboardId: dashboard.id,
        widgetId: cell.widget.id,
        role: "cell",
        mark: { row: 0 },
        answer: { columns: ["bucket", "deploys"], rows: [["2026-10-01", 3]] },
      })
    );

    const dialog = await screen.findByRole("dialog", { name: "Deploys" });
    expect(
      await within(dialog).findByText(
        "Couldn't narrow the rows to the clicked mark, so all rows show."
      )
    ).toBeInTheDocument();
    const drilled = fetchWithAuth.mock.calls.find(([url]) =>
      String(url).endsWith("/drilldown")
    );
    expect(JSON.parse(String(drilled?.[1]?.body))).not.toHaveProperty("point");
  });

  it("opens the drilldown of a mark a viewer who is not an admin picks", async () => {
    role.isAdmin = false;
    const dashboard = await shownDashboard(
      await hostOf("board-n", { ...READ, access: "viewer" })
    );
    const [cell] = dashboard.layout.cells;

    expect(cell.widget.render).toMatchObject({ drill_down: "host" });
    act(() =>
      fx.onMarkPick?.({
        dashboardId: dashboard.id,
        widgetId: cell.widget.id,
        role: "cell",
        mark: { row: 0, series: 0 },
      })
    );

    expect(
      await screen.findByRole("dialog", { name: "Deploys" })
    ).toBeInTheDocument();
  });

  it("reports a failed cell once with its kind, role, widget type and Insight ids, and without its message", async () => {
    const dashboard = await shownDashboard(await hostOf("board-x"));
    const [cell] = dashboard.layout.cells;
    const failure = {
      scope: "cell",
      kind: "transform",
      widgetType: "frontx.dashboard.widget.cartesian_chart.v1~",
      role: "larger_view",
      retryable: false,
      message: "No such key: alice@example.com",
    } as const;

    act(() =>
      fx.onFailure!({
        ...failure,
        dashboardId: dashboard.id,
        widgetId: cell.larger_view!.id,
      })
    );
    act(() =>
      fx.onFailure!({
        ...failure,
        dashboardId: "gts.frontx.dashboard.dashboard.dashboard.v1~another",
        widgetId: "another-widget",
      })
    );

    const reports = vi.mocked(Sentry.captureMessage).mock.calls;
    expect(reports).toEqual([
      [
        `A FrontX dashboard cell failed: ${cell.larger_view!.id}`,
        {
          level: "error",
          fingerprint: ["frontx-cell-failure", "transform"],
          tags: {
            "frontx.failure_kind": "transform",
            "frontx.role": "larger_view",
            "frontx.widget_type": failure.widgetType,
            "insight.dashboard_id": "board-x",
            "insight.widget_id": "w1",
          },
        },
      ],
      [
        "A FrontX dashboard cell failed: another-widget",
        {
          level: "error",
          fingerprint: ["frontx-cell-failure", "transform"],
          tags: {
            "frontx.failure_kind": "transform",
            "frontx.role": "larger_view",
            "frontx.widget_type": failure.widgetType,
          },
        },
      ],
    ]);
    expect(JSON.stringify(reports)).not.toContain("alice@example.com");
  });

  it("reports a dashboard that fails to load with its kind and Insight id, and without its message", async () => {
    const dashboard = await shownDashboard(await hostOf("board-dx"));

    act(() =>
      fx.onFailure!({
        scope: "dashboard",
        kind: "file",
        dashboardId: dashboard.id,
        message: "No such key: alice@example.com",
      })
    );

    const reports = vi.mocked(Sentry.captureMessage).mock.calls;
    expect(reports).toEqual([
      [
        `A FrontX dashboard failed: ${dashboard.id}`,
        {
          level: "error",
          fingerprint: ["frontx-dashboard-failure", "file"],
          tags: {
            "frontx.failure_kind": "file",
            "insight.dashboard_id": "board-dx",
          },
        },
      ],
    ]);
    expect(JSON.stringify(reports)).not.toContain("alice@example.com");
  });

  it("keeps a drawn cell drawn while it runs again", async () => {
    await hostOf("board-keep");

    expect(fx.drawnRoot?.options).toEqual({ keepDrawing: true });
  });

  it("lets a new root read the first board at its first load, with no refresh", async () => {
    vi.resetModules();
    const { default: FirstBoard } =
      await import("@/components/custom/frontx-board");
    const before = fx.refreshes;

    render(<FirstBoard id="board-first" read={READ} range="P7D" />, {
      wrapper,
    });
    await screen.findByTestId("frontx-dashboard");

    expect(fx.refreshes).toBe(before);
  });

  it("refreshes the root for a board with other content, and not for the same board drawn again", async () => {
    const { rerender } = render(
      <FrontxBoard id="board-r1" read={READ} range="P7D" />,
      { wrapper }
    );
    await screen.findByTestId("frontx-dashboard");
    const before = fx.refreshes;

    rerender(<FrontxBoard id="board-r1" read={READ} range="P7D" />);
    expect(fx.refreshes).toBe(before);

    rerender(<FrontxBoard id="board-r2" read={READ} range="P7D" />);
    await waitFor(() => expect(fx.refreshes).toBe(before + 1));
  });

  it("says so when the widgets do not load", async () => {
    fetchWithAuth.mockResolvedValue(json({ detail: "nope" }, 500));
    render(<FrontxBoard id="board-g" read={READ} range={undefined} />, {
      wrapper,
    });

    expect(
      await screen.findByRole("status", { name: "nope" })
    ).toBeInTheDocument();
    expect(screen.queryByTestId("frontx-dashboard")).not.toBeInTheDocument();
  });
});

describe("FrontxBoard widget menu", () => {
  const EDITED: DashboardRead = {
    ...READ,
    access: "editor",
    body: {
      title: "Board",
      items: [
        { heading: "Delivery" },
        { widget: "w1" },
        { widget: "w1", size: "large" },
      ],
      time_ranges: ["P7D", "P30D"],
      default_range: "P30D",
    },
  };

  interface Served {
    widgets?: DashboardWidget[];
    dependents?: () => Response | Promise<Response>;
    stored?: DashboardRead["body"];
    name?: string;
    metrics?: Record<string, unknown>;
  }

  function serving(
    read: DashboardRead,
    answerPut: () => Response | Promise<Response>,
    {
      widgets = WIDGETS,
      dependents = () => json({ holders: [], hidden: 0 }),
      stored: storedFirst = read.body,
      name = read.name,
      metrics = {},
    }: Served = {}
  ) {
    let stored = storedFirst;
    let drawn = widgets;
    const puts: unknown[] = [];
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (init?.method === "PUT") {
          const sent = JSON.parse(String(init.body)) as {
            body: DashboardRead["body"] & DashboardWidget["body"];
          };
          puts.push(sent);
          const answer = await answerPut();
          if (!answer.ok) return answer;
          if (url.includes("/widgets/")) {
            drawn = drawn.map((one) =>
              url.endsWith(`/${one.id}`) ? { ...one, body: sent.body } : one
            );
          } else {
            stored = sent.body;
          }
          return answer;
        }
        if (init?.method === "POST") {
          return json({ columns: ["bucket", "deploys"], rows: [] });
        }
        if (url.endsWith("/widgets")) return json({ items: drawn });
        if (url.endsWith("/dependents")) return dependents();

        const metric = /\/metrics\/([^/]+)$/.exec(url)?.[1];
        if (metric !== undefined) {
          return metric in metrics
            ? json(metrics[metric])
            : json({ detail: "no such metric" }, 404);
        }
        const widget = /\/widgets\/([^/]+)$/.exec(url)?.[1];
        if (widget !== undefined) {
          const one = drawn.find((each) => each.id === widget);
          return json({ name: one?.name, body: one?.body });
        }
        return json({
          name,
          body: stored,
          access: read.access,
          owner_person_id: null,
        });
      }
    );
    return puts;
  }

  function deferred() {
    let release: (answer: Response) => void = () => undefined;
    const answer = new Promise<Response>((resolve) => {
      release = resolve;
    });
    return { answer, release };
  }

  async function showPage(id: string, read: DashboardRead) {
    // INVARIANT: the app keeps a read for an hour, so a save can start from a cached board that another writer changed since.
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false, staleTime: 60 * 60_000 },
        mutations: { retry: false },
      },
    });
    client.setQueryData(dashboardReadQuery(id).queryKey, read);
    function Page() {
      const { data } = useQuery(dashboardReadQuery(id));
      return data ? <FrontxBoard id={id} read={data} range="P30D" /> : null;
    }
    render(
      <QueryClientProvider client={client}>
        <Page />
      </QueryClientProvider>
    );
    await screen.findByTestId("frontx-dashboard");
    return fx.drawnRoot!.host;
  }

  function drawAction(action: CellAction) {
    const view = render(
      <CellFrame title="Cell" state="shown" actions={[action]} />
    );
    return within(view.container).getByRole("button", { name: action.label });
  }

  async function openSubmenu(action: CellAction, submenu: string) {
    const user = userEvent.setup();
    drawAction(action).focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu", { name: action.label });
    await waitFor(() => expect(menu).toContainElement(focused()));
    await arrowDownTo(user, "menuitem", submenu);
    await user.keyboard("{ArrowRight}");
    return user;
  }

  async function choose(action: CellAction, submenu: string, option: string) {
    const user = await openSubmenu(action, submenu);
    await waitFor(() =>
      expect(focused()).toHaveAttribute("role", "menuitemradio")
    );
    await waitFor(() =>
      expect(screen.getByRole("menuitemradio", { name: option })).toBeEnabled()
    );
    await arrowDownTo(user, "menuitemradio", option);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  }

  async function arrowDownTo(
    user: ReturnType<typeof userEvent.setup>,
    role: "menuitem" | "menuitemradio",
    name: string
  ) {
    for (let step = 0; step < 12; step += 1) {
      if (focused() === screen.getByRole(role, { name })) return;
      await user.keyboard("{ArrowDown}");
    }
    expect(screen.getByRole(role, { name })).toHaveFocus();
  }

  const chooseSize = (action: CellAction, size: string) =>
    choose(action, "Size", size);

  const focused = () => document.activeElement as HTMLElement | null;

  const moreOf = (dashboard: FrontxDashboard, widgetId: string) =>
    actionsOf(dashboard, widgetId).find((action) =>
      action.label.startsWith("More")
    )!;

  const chartLabels = () =>
    screen.getAllByRole("menuitemradio").map((item) => item.textContent);

  it.each([
    ["owner", true, ["Details", "More for Deploys"]],
    ["editor", true, ["Details", "More for Deploys"]],
    ["ownerless", true, ["Details", "More for Deploys"]],
    ["editor", false, ["Details", "More for Deploys"]],
    ["viewer", true, ["Details"]],
    ["viewer", false, ["Details"]],
  ] as const)(
    "gives a widget cell on a board the person reaches as %s, admin %s, the actions %j, and its larger view no More",
    async (access, admin, labels) => {
      role.isAdmin = admin;
      const dashboard = await shownDashboard(
        await hostOf(`board-menu-${access}-${admin}`, { ...READ, access })
      );
      const [cell] = dashboard.layout.cells;

      expect(
        actionsOf(dashboard, cell.widget.id).map((action) => action.label)
      ).toEqual(labels);
      expect(
        actionsOf(dashboard, cell.larger_view!.id, "larger_view").map(
          (action) => action.label
        )
      ).toEqual(["Details"]);
    }
  );

  it("resizes one widget from its More menu by keyboard, saves only that item's size, and redraws the board in place", async () => {
    const puts = serving(EDITED, () => new Response(null, { status: 204 }));
    const host = await showPage("board-resize", EDITED);
    const before = await shownDashboard(host);
    const [, first, second] = before.layout.cells;

    await chooseSize(moreOf(before, first.widget.id), "Small");

    await waitFor(() =>
      expect(puts).toEqual([
        {
          name: "Board",
          body: {
            title: "Board",
            items: [
              { heading: "Delivery" },
              { widget: "w1", size: "small" },
              { widget: "w1", size: "large" },
            ],
            time_ranges: ["P7D", "P30D"],
            default_range: "P30D",
          },
        },
      ])
    );
    const after = await shownDashboard(host);
    expect(after.layout.cells[1]).toMatchObject({
      size: "small",
      widget: { id: first.widget.id },
    });
    expect(after.layout.cells[2]).toMatchObject({
      size: "large",
      widget: { id: second.widget.id },
    });
    expect(toast.add).not.toHaveBeenCalled();
  });

  it("saves the size onto the board as it is stored now, so a change another writer made after the board loaded stays", async () => {
    const puts = serving(EDITED, () => new Response(null, { status: 204 }), {
      name: "Board renamed",
      stored: {
        title: "Board renamed",
        items: [
          { heading: "Delivery" },
          { widget: "w1" },
          { widget: "w1", size: "large" },
          { text: "Added later." },
        ],
        widgets: ["w2"],
        time_ranges: ["P7D"],
      },
    });
    const host = await showPage("board-fresh", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;

    await chooseSize(moreOf(before, first.widget.id), "Small");

    await waitFor(() =>
      expect(puts).toEqual([
        {
          name: "Board renamed",
          body: {
            title: "Board renamed",
            items: [
              { heading: "Delivery" },
              { widget: "w1", size: "small" },
              { widget: "w1", size: "large" },
              { text: "Added later." },
              { widget: "w2" },
            ],
            time_ranges: ["P7D"],
          },
        },
      ])
    );
  });

  it.each([
    [
      "resizes the widget where it moved to when the board holds it once",
      [{ heading: "Moved" }, { heading: "Delivery" }, { widget: "w1" }],
      [
        {
          name: "Board",
          body: {
            title: "Board",
            items: [
              { heading: "Moved" },
              { heading: "Delivery" },
              { widget: "w1", size: "small" },
            ],
          },
        },
      ],
      [],
    ],
    [
      "saves nothing and says the board changed when the widget is gone or held twice elsewhere",
      [{ widget: "w1" }, { heading: "Delivery" }, { widget: "w1" }],
      [],
      [
        {
          type: "error",
          title:
            "The board changed after it was opened. Try again on the board as it is now.",
        },
      ],
    ],
  ])("%s", async (_case, items, expectedPuts, expectedToasts) => {
    const read: DashboardRead = {
      ...EDITED,
      body: {
        title: "Board",
        items: [{ heading: "Delivery" }, { widget: "w1" }],
      },
    };
    const puts = serving(read, () => new Response(null, { status: 204 }), {
      stored: { title: "Board", items },
    });
    const host = await showPage(`board-moved-${expectedPuts.length}`, read);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;

    await chooseSize(moreOf(before, first.widget.id), "Small");

    await waitFor(() =>
      expect(toastsOf(vi.mocked(toast.add), "error")).toEqual(expectedToasts)
    );
    await waitFor(() => expect(puts).toEqual(expectedPuts));
  });

  it("runs a board's saves one after another, so the second save reads the size the first one stored", async () => {
    const first = deferred();
    let answered = 0;
    const puts = serving(EDITED, () => {
      answered += 1;
      return answered === 1
        ? first.answer
        : new Response(null, { status: 204 });
    });
    const host = await showPage("board-queue", EDITED);
    const before = await shownDashboard(host);
    const [, one, two] = before.layout.cells;

    await chooseSize(moreOf(before, one.widget.id), "Small");
    await waitFor(() => expect(puts).toHaveLength(1));
    await chooseSize(moreOf(before, two.widget.id), "Medium");
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(puts).toHaveLength(1);

    first.release(new Response(null, { status: 204 }));

    await waitFor(() => expect(puts).toHaveLength(2));
    expect(puts[1]).toMatchObject({
      body: {
        items: [
          { heading: "Delivery" },
          { widget: "w1", size: "small" },
          { widget: "w1", size: "medium" },
        ],
      },
    });
    const after = await shownDashboard(host);
    await waitFor(() =>
      expect(after.layout.cells.slice(1).map((cell) => cell.size)).toEqual([
        "small",
        "medium",
      ])
    );
  });

  it("marks the widget's current size in the menu and says the More button's menu is open", async () => {
    serving(EDITED, () => new Response(null, { status: 204 }));
    const host = await showPage("board-current", EDITED);
    const dashboard = await shownDashboard(host);
    const [, , large] = dashboard.layout.cells;
    const user = userEvent.setup();
    const more = moreOf(dashboard, large.widget.id);
    expect(more.menu).toEqual({ open: false });

    await user.click(drawAction(more));
    await user.click(await screen.findByRole("menuitem", { name: "Size" }));

    expect(
      await screen.findByRole("menuitemradio", { name: "Full width" })
    ).toHaveAttribute("aria-checked", "true");
    expect(
      screen.getByRole("menuitemradio", { name: "Medium" })
    ).toHaveAttribute("aria-checked", "false");
    expect(moreOf(dashboard, large.widget.id).menu).toEqual({ open: true });
  });

  it("puts the size back and says so when the save fails", async () => {
    serving(EDITED, () => json({}, 500));
    const host = await showPage("board-refused", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;

    await chooseSize(moreOf(before, first.widget.id), "Full width");

    await waitFor(() =>
      expect(toastsOf(vi.mocked(toast.add), "error")).toEqual([
        { type: "error", title: "The widget could not be resized." },
      ])
    );
    const after = await shownDashboard(host);
    expect(after.layout.cells[1]).toMatchObject({ size: "medium" });
  });

  const PIE =
    "gts.frontx.dashboard.widget.widget.v1~frontx.dashboard.widget.data_widget.v1~frontx.dashboard.widget.pie_chart.v1~";

  it("changes a widget's chart type by keyboard from its More menu, saves only the widget's new body, and redraws the board in place", async () => {
    const puts = serving(EDITED, () => new Response(null, { status: 204 }));
    const host = await showPage("board-chart", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;

    await choose(moreOf(before, first.widget.id), "Chart type", "Pie");

    await waitFor(() =>
      expect(puts).toEqual([
        {
          name: "Deploys",
          body: { type: "pie", metric: "m", label: "bucket", value: "deploys" },
        },
      ])
    );
    expect(
      fetchWithAuth.mock.calls.find(([, init]) => init?.method === "PUT")?.[0]
    ).toMatch(/\/widgets\/w1$/);
    await waitFor(async () => {
      const after = await shownDashboard(host);
      expect(
        after.layout.cells
          .slice(1)
          .map((cell) => cell.widget.id.startsWith(PIE))
      ).toEqual([true, true]);
    });
    expect(toast.add).not.toHaveBeenCalled();
  });

  it("changes the chart type of the widget as it is stored now, keeping a change another writer made after the board loaded", async () => {
    serving(EDITED, () => new Response(null, { status: 204 }));
    const host = await showPage("board-chart-fresh", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;
    const stored: DashboardWidget = {
      ...WIDGETS[0],
      name: "Deploys renamed",
      body: {
        type: "line",
        metric: "m2",
        title: "Retitled",
        x: "bucket",
        y: "deploys",
      },
    };
    const sent = serving(EDITED, () => new Response(null, { status: 204 }), {
      widgets: [stored],
    });

    await choose(moreOf(before, first.widget.id), "Chart type", "Bar");

    await waitFor(() =>
      expect(sent).toEqual([
        {
          name: "Deploys renamed",
          body: {
            type: "bar",
            metric: "m2",
            title: "Retitled",
            x: "bucket",
            y: "deploys",
          },
        },
      ])
    );
  });

  it("saves no chart type and says the board changed when the stored widget no longer takes it", async () => {
    serving(EDITED, () => new Response(null, { status: 204 }));
    const host = await showPage("board-chart-gone", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;
    const action = moreOf(before, first.widget.id);
    serving(EDITED, () => new Response(null, { status: 204 }), {
      widgets: [
        {
          ...WIDGETS[0],
          body: { type: "table", metric: "m", columns: ["bucket"] },
        },
      ],
    });

    await choose(action, "Chart type", "Bar");

    await waitFor(() =>
      expect(toastsOf(vi.mocked(toast.add), "error")).toEqual([
        {
          type: "error",
          title:
            "The board changed after it was opened. Try again on the board as it is now.",
        },
      ])
    );
    expect(
      fetchWithAuth.mock.calls.filter(([, init]) => init?.method === "PUT")
    ).toEqual([]);
  });

  it("offers only the chart types the widget's columns fit, marks its own, and says which other boards the change reaches", async () => {
    serving(EDITED, () => new Response(null, { status: 204 }), {
      dependents: () =>
        json({
          holders: [
            { kind: "dashboards", id: "board-reach", name: "Board" },
            { kind: "dashboards", id: "other", name: "Other" },
          ],
          hidden: 1,
        }),
    });
    const host = await showPage("board-reach", EDITED);
    const dashboard = await shownDashboard(host);
    const [, first] = dashboard.layout.cells;

    await openSubmenu(moreOf(dashboard, first.widget.id), "Chart type");

    expect(
      await screen.findByText("Also changes it on 2 other boards")
    ).toBeInTheDocument();
    expect(chartLabels()).toEqual([
      "Line",
      "Area",
      "Bar",
      "Horizontal bar",
      "Pie",
      "Calendar heatmap",
    ]);
    expect(screen.getByRole("menuitemradio", { name: "Line" })).toHaveAttribute(
      "aria-checked",
      "true"
    );
  });

  it("holds the chart types until it knows which other boards hold the widget, and warns in general when it cannot find out", async () => {
    const reach = deferred();
    serving(EDITED, () => new Response(null, { status: 204 }), {
      dependents: () => reach.answer,
    });
    const host = await showPage("board-reach-unknown", EDITED);
    const dashboard = await shownDashboard(host);
    const [, first] = dashboard.layout.cells;

    await openSubmenu(moreOf(dashboard, first.widget.id), "Chart type");

    expect(
      await screen.findByText("Checking other boards…")
    ).toBeInTheDocument();
    expect(screen.getByRole("menuitemradio", { name: "Pie" })).toHaveAttribute(
      "aria-disabled",
      "true"
    );

    reach.release(json({ detail: "busy" }, 504));

    expect(
      await screen.findByText("It may also change on other boards")
    ).toBeInTheDocument();
    expect(
      screen.getByRole("menuitemradio", { name: "Pie" })
    ).not.toHaveAttribute("aria-disabled", "true");
  });

  const DRILLED: DashboardWidget = {
    id: "w1",
    name: "Deploys",
    body: {
      type: "bar",
      metric: "m",
      detail: "rows",
      x: "bucket",
      y: "deploys",
      series: "team",
    },
  };

  it.each([
    [
      "offers the types that narrow by the series when the detail metric holds that column",
      {
        rows: {
          name: "Rows",
          body: {
            table: "t",
            fields: [{ field: "team", type: "string", as_name: "team" }],
          },
        },
      },
      true,
    ],
    [
      "leaves out the types that narrow by the series when the detail metric lacks that column",
      {
        rows: {
          name: "Rows",
          body: {
            table: "t",
            fields: [{ field: "id", type: "string", as_name: "id" }],
          },
        },
      },
      false,
    ],
    [
      "leaves out the types that narrow by the series when the detail metric cannot be read",
      {},
      false,
    ],
  ])("%s", async (_case, metrics, offered) => {
    const read: DashboardRead = {
      ...EDITED,
      body: { title: "Board", items: [{ widget: "w1" }] },
    };
    serving(read, () => new Response(null, { status: 204 }), {
      widgets: [DRILLED],
      metrics,
    });
    const host = await showPage(
      `board-drilled-${String(offered)}-${Object.keys(metrics).length}`,
      read
    );
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;

    await openSubmenu(moreOf(dashboard, cell.widget.id), "Chart type");
    await waitFor(() =>
      expect(
        fetchWithAuth.mock.calls.some(([url]) =>
          String(url).endsWith("/metrics/rows")
        )
      ).toBe(true)
    );

    const grouped = [
      "Line",
      "Area",
      "Stacked bar",
      "Horizontal stacked bar",
      "100% stacked bar",
      "Horizontal 100% stacked bar",
    ];
    await waitFor(() =>
      expect(chartLabels()).toEqual(
        offered ? [...grouped, "Treemap", "Heatmap"] : grouped
      )
    );
  });

  it.each<[string, DashboardWidget["body"]]>([
    ["a stat", { type: "stat", metric: "m", value: "deploys" }],
    ["a table", { type: "table", metric: "m", columns: ["bucket", "deploys"] }],
  ])("offers no chart type for %s", async (kind, body) => {
    serving(EDITED, () => new Response(null, { status: 204 }), {
      widgets: [{ id: "w1", name: "Deploys", body }],
    });
    const host = await showPage(`board-plain-${kind}`, EDITED);
    const dashboard = await shownDashboard(host);
    const [, first] = dashboard.layout.cells;

    await openSubmenu(moreOf(dashboard, first.widget.id), "Size");

    expect(
      screen.queryByRole("menuitem", { name: "Chart type" })
    ).not.toBeInTheDocument();
  });

  it("puts the chart type back and says so when the save fails", async () => {
    serving(EDITED, () => json({}, 500));
    const host = await showPage("board-chart-refused", EDITED);
    const before = await shownDashboard(host);
    const [, first] = before.layout.cells;

    await choose(moreOf(before, first.widget.id), "Chart type", "Bar");

    await waitFor(() =>
      expect(toastsOf(vi.mocked(toast.add), "error")).toEqual([
        { type: "error", title: "The chart type could not be changed." },
      ])
    );
    const after = await shownDashboard(host);
    expect(after.layout.cells[1].widget.id).toBe(first.widget.id);
  });
});

describe("FrontxBoard compared stat", () => {
  const STAT: DashboardWidget = {
    id: "w1",
    name: "Deploys",
    body: {
      type: "stat",
      metric: "m",
      value: "n",
      compare: {},
      sparkline: true,
    },
    clock: { field: "day", from: "metric" },
  };
  const STAT_READ: DashboardRead = {
    ...READ,
    body: { title: "Board", items: [{ widget: "w1" }], time_ranges: ["P30D"] },
  };

  function answering(
    previous: (body: { previous?: boolean }) => Response,
    periods = () => json({ columns: ["bucket", "n"], rows: [] }),
    widget = STAT
  ) {
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) => {
        if (init?.method !== "POST") return json({ items: [widget] });

        const body = JSON.parse(String(init.body ?? "{}")) as {
          bucket?: boolean;
          previous?: boolean;
        };
        if (body.bucket) return periods();
        return body.previous
          ? previous(body)
          : json({ columns: ["n"], rows: [[125]] });
      }
    );
  }

  const ask = (host: DashboardHost, board: string, range: string) =>
    host.request(
      {
        method: "POST",
        path: runPath(board),
        body: { bucket: false, range },
      },
      new AbortController().signal
    ) as Promise<{ previous?: unknown }>;

  const bodies = () => runs().map(([, init]) => JSON.parse(String(init.body)));

  it("runs the previous period and the periods beside the run over a bounded range, and answers the run and the previous period", async () => {
    answering(() => json({ columns: ["n"], rows: [[100]] }));
    const host = await hostOf("board-c1", STAT_READ, "P30D");

    const answer = await ask(host, "board-c1", "P30D");

    expect(bodies()).toEqual([
      { bucket: false, range: "P30D" },
      { bucket: false, range: "P30D", previous: true },
      { range: "P30D", bucket: true },
    ]);
    expect(answer).toMatchObject({
      rows: [[125]],
      previous: { columns: ["n"], rows: [[100]], at: { n: 0 } },
    });
  });

  it("runs no periods for a stat without a sparkline", async () => {
    const plain: DashboardWidget = {
      ...STAT,
      body: { type: "stat", metric: "m", value: "n", compare: {} },
    };
    answering(() => json({ columns: ["n"], rows: [[100]] }), undefined, plain);
    const host = await hostOf("board-c6", STAT_READ, "P30D");

    await ask(host, "board-c6", "P30D");

    expect(bodies()).toEqual([
      { bucket: false, range: "P30D" },
      { bucket: false, range: "P30D", previous: true },
    ]);
  });

  it("names the sparkline points by the grain the metric fixes", async () => {
    const week = (start: string, end: string, row: number) => ({
      start: `${start}T00:00:00Z`,
      end: `${end}T00:00:00Z`,
      complete: true,
      row,
    });
    answering(
      () => json({ columns: ["n"], rows: [[100]] }),
      () =>
        json({
          columns: ["bucket", "n"],
          rows: [
            ["2026-11-02", 3],
            ["2026-11-09", 5],
          ],
          periods: [
            week("2026-11-02", "2026-11-09", 0),
            week("2026-11-09", "2026-11-16", 1),
          ],
        }),
      { ...STAT, grain: "week" }
    );
    const host = await hostOf("board-c7", STAT_READ, "P30D");

    const answer = await ask(host, "board-c7", "P30D");

    expect(answer).toMatchObject({
      sparkline: [3, 5],
      sparkline_labels: ["Week of Nov 2", "Week of Nov 9"],
    });
  });

  it("runs no previous period over all time, and reads the periods over all time", async () => {
    answering(() => json({ columns: ["n"], rows: [[100]] }));
    const host = await hostOf("board-c2", STAT_READ, "inf");

    const answer = await ask(host, "board-c2", "inf");

    expect(bodies()).toEqual([
      { bucket: false, range: "inf" },
      { range: "inf", bucket: true },
    ]);
    expect(answer).not.toHaveProperty("previous");
  });

  it("answers the run without a previous period when that run fails", async () => {
    answering(() => json({ detail: "no window" }, 400));
    const host = await hostOf("board-c3", STAT_READ, "P30D");

    const answer = await ask(host, "board-c3", "P30D");

    expect(answer).toMatchObject({ rows: [[125]], previous: null });
  });

  it("answers the run without a sparkline when the periods run fails", async () => {
    answering(
      () => json({ columns: ["n"], rows: [[100]] }),
      () => json({ detail: "no window" }, 400)
    );
    const host = await hostOf("board-c4", STAT_READ, "P30D");

    const answer = await ask(host, "board-c4", "P30D");

    expect(answer).toMatchObject({ rows: [[125]] });
    expect(answer).not.toHaveProperty("sparkline");
  });

  const LAST: DashboardWidget = {
    ...STAT,
    body: { type: "stat", metric: "m", value: "n", value_of: "last_period" },
  };

  it("runs only the periods for a stat that shows its last period", async () => {
    answering(() => json({ columns: ["n"], rows: [[100]] }), undefined, LAST);
    const host = await hostOf("board-c5", STAT_READ, "P30D");

    await ask(host, "board-c5", "P30D");

    expect(bodies()).toEqual([{ range: "P30D", bucket: true }]);
  });

  it("hides Details on a stat that shows its last period while the warehouse refuses its periods run as busy", async () => {
    answering(
      () => json({ columns: ["n"], rows: [[100]] }),
      () => json({ detail: "busy" }, 429),
      LAST
    );
    const host = await hostOf("board-c6", STAT_READ, "P30D");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual(["Details"]);

    await expect(ask(host, "board-c6", "P30D")).rejects.toMatchObject({
      status: 429,
    });

    await waitFor(() =>
      expect(heldLabelsOf(dashboard, cell.widget.id)).toEqual([])
    );
  });

  function answeringPeriods(
    drilldowns: unknown[],
    rows: unknown[][],
    periods: { start: string; end: string; complete: boolean }[]
  ) {
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (url.endsWith("/drilldown")) {
          drilldowns.push(JSON.parse(String(init?.body)));
          return json({
            selection: { metric: "m", sort: null },
            columns: [],
            rows: [],
            next_cursor: null,
          });
        }
        if (init?.method === "POST") {
          return json({
            columns: ["bucket", "n"],
            rows,
            periods: periods.map((period, at) => ({
              ...period,
              row: at < rows.length ? at : null,
            })),
          });
        }
        if (url.includes("/metrics/")) {
          return json({
            name: "m",
            body: { table: "t", fields: [] },
            clock: { field: "day", from: "metric" },
          });
        }
        return json({ items: [LAST] });
      }
    );
  }

  const WHOLE_RANGE = /The card shows only the last complete hour/;

  it("opens the rows of the last complete period from a stat that shows its last period", async () => {
    const drilldowns: unknown[] = [];
    answeringPeriods(
      drilldowns,
      [
        ["2026-11-16 00:00:00", 8],
        ["2026-11-17 00:00:00", 16],
      ],
      [
        {
          start: "2026-11-16T00:00:00Z",
          end: "2026-11-17T00:00:00Z",
          complete: true,
        },
        {
          start: "2026-11-17T00:00:00Z",
          end: "2026-11-18T00:00:00Z",
          complete: true,
        },
        {
          start: "2026-11-18T00:00:00Z",
          end: "2026-11-19T00:00:00Z",
          complete: false,
        },
      ]
    );
    const host = await hostOf("board-c7", STAT_READ, "P30D");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    await ask(host, "board-c7", "P30D");

    act(() => actionsOf(dashboard, cell.widget.id)[0].onSelect());

    await waitFor(() =>
      expect(drilldowns).toContainEqual(
        expect.objectContaining({
          range: "2026-11-17/2026-11-18",
          bucket: false,
        })
      )
    );
    expect(screen.queryByText(WHOLE_RANGE)).toBeNull();
  });

  it("opens the rows of the whole range from a stat that shows its last hour, and says so", async () => {
    const drilldowns: unknown[] = [];
    answeringPeriods(
      drilldowns,
      [
        ["2026-11-17 21:00:00", 8],
        ["2026-11-17 22:00:00", 16],
      ],
      [
        {
          start: "2026-11-17T21:00:00Z",
          end: "2026-11-17T22:00:00Z",
          complete: true,
        },
        {
          start: "2026-11-17T22:00:00Z",
          end: "2026-11-17T23:00:00Z",
          complete: true,
        },
      ]
    );
    const read: DashboardRead = {
      ...STAT_READ,
      body: { ...STAT_READ.body, time_ranges: ["PDC"] },
    };
    const host = await hostOf("board-c8", read, "PDC");
    const dashboard = await shownDashboard(host);
    const [cell] = dashboard.layout.cells;
    await ask(host, "board-c8", "PDC");

    act(() => actionsOf(dashboard, cell.widget.id)[0].onSelect());

    await waitFor(() =>
      expect(drilldowns).toContainEqual(
        expect.objectContaining({ range: "PDC", bucket: false })
      )
    );
    expect(
      screen.getByText(
        "These rows cover all of Yesterday. The card shows only the last complete hour."
      )
    ).toBeInTheDocument();
  });
});
