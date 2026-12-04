import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  RENDER_WIDGET_ACTION_ID,
  type WidgetEntries,
} from "@gears-frontx/frontx-dashboard-root";

import type { DashboardRead, DashboardWidget } from "@/api/custom-client";
import FrontxBoard from "@/components/custom/frontx-board";
import { dashboardReadQuery } from "@/queries/custom";
import { wrapper } from "@/test/alerts";
import METRIC_CARD from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/widgets/bundles/metric_card/mfe.json";

const fx = vi.hoisted(() => ({
  roots: 0,
  loads: [] as Promise<unknown>[],
  requests: [] as string[],
  entries: {} as WidgetEntries,
  parts: [] as unknown[],
  gate: Promise.resolve(),
}));

vi.mock("@gears-frontx/frontx-dashboard-root", async (importOriginal) => {
  const real =
    await importOriginal<
      typeof import("@gears-frontx/frontx-dashboard-root")
    >();
  return {
    ...real,
    DashboardRoot: class extends real.DashboardRoot {
      constructor(
        options: ConstructorParameters<typeof real.DashboardRoot>[0]
      ) {
        const { host } = options;
        super({
          ...options,
          entries: fx.entries,
          host: {
            ...host,
            request: (request, signal) => {
              fx.requests.push(request.path);
              return host.request(request, signal);
            },
          },
        });
        fx.roots += 1;
      }

      load(dashboardId: string) {
        const loading = super.load(dashboardId);
        fx.loads.push(loading);
        return loading;
      }
    },
    loadWidgetParts: vi.fn(async () => {
      await fx.gate;
      return fx.parts;
    }),
  };
});

// INVARIANT: the part registers the stat's widget type as a build does, and the entry below stands in for its widget.
const METRIC_CARD_PART = {
  types: METRIC_CARD.schemas,
  instances: [
    {
      id: METRIC_CARD.manifest.id,
      name: METRIC_CARD.manifest.id,
      metaData: {
        name: METRIC_CARD.manifest.id,
        type: "app",
        buildInfo: {
          buildVersion: "0.0.0",
          buildName: METRIC_CARD.manifest.id,
        },
        remoteEntry: { name: "remoteEntry.js", path: "", type: "module" },
        globalName: METRIC_CARD.manifest.id,
        publicPath: "/widgets/metric_card/",
      },
      shared: [],
    },
    ...METRIC_CARD.entries.map((entry) => ({
      ...entry,
      exposeAssets: {
        js: { sync: [], async: [] },
        css: { sync: [], async: [] },
      },
    })),
  ],
};

fx.entries = Object.fromEntries(
  METRIC_CARD.entries.map((entry) => [
    entry.id,
    () => {
      let output: HTMLOutputElement | undefined;
      return {
        mount(container, bridge) {
          output = document.createElement("output");
          container.append(output);
          bridge.registerActionHandler(RENDER_WIDGET_ACTION_ID, {
            handleAction: async (_type, payload) => {
              const { render, data } = payload as {
                render: { value_label?: string };
                data?: { value?: unknown };
              };
              if (output)
                output.textContent = `${render.value_label ?? ""}: ${String(data?.value)}`;
            },
          });
        },
        unmount() {
          output?.remove();
        },
      };
    },
  ])
);

const fetchWithAuth = vi.hoisted(() => vi.fn());
vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth }));

const WIDGETS: DashboardWidget[] = [
  {
    id: "w1",
    name: "Deploys",
    body: { type: "line", metric: "m", x: "bucket", y: "deploys" },
  },
  {
    id: "w2",
    name: "Lead time",
    body: { type: "line", metric: "m", x: "bucket", y: "hours" },
  },
];

const readOf = (widgets: string[]): DashboardRead => ({
  name: "Board",
  body: { title: "Board", items: widgets.map((widget) => ({ widget })) },
  tags: [],
  ownerPersonId: null,
  ownerName: null,
  access: "owner",
  visibility: null,
  folders: [],
  carries: false,
});

// INVARIANT: the observer records each loader as React adds it, so a loader that a later commit removes still counts.
function watchLoaders(inside: (status: Element) => boolean) {
  const seen: Element[] = [];
  const observer = new MutationObserver((records) => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (!(node instanceof Element)) continue;
        const statuses = [node, ...node.querySelectorAll("[role=status]")];
        seen.push(
          ...statuses.filter(
            (status) =>
              status.getAttribute("role") === "status" && inside(status)
          )
        );
      }
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
  return { seen, stop: () => observer.disconnect() };
}

const outsideCells = (status: Element) =>
  status.closest("[data-cell-frame]") === null;

const inCells = (status: Element) =>
  status.closest("[data-cell-frame]") !== null;

const inFramelessCell = (status: Element) =>
  status.closest('[data-cell-frame="none"]') !== null;

const CANNOT = "This widget couldn't be loaded.";

const json = (body: unknown) =>
  new Response(JSON.stringify(body), {
    headers: { "Content-Type": "application/json" },
  });

const statOutput = (title: string) =>
  screen
    .getByRole("group", { name: title })
    .querySelector("[data-widget-extension]")
    ?.shadowRoot?.querySelector("output");

const statText = (title: string) => statOutput(title)?.textContent ?? "";

beforeEach(() => {
  fx.parts = [];
  fx.gate = Promise.resolve();
  fx.requests.length = 0;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  fetchWithAuth.mockImplementation(
    async () =>
      new Response(JSON.stringify({ items: WIDGETS }), {
        headers: { "Content-Type": "application/json" },
      })
  );
});

describe("FrontxBoard on the FrontX runtime", () => {
  it("shows an edited board and another board without a page reload, on one root", async () => {
    const view = render(
      <FrontxBoard id="board-a" read={readOf(["w1"])} range={undefined} />,
      { wrapper }
    );
    expect(
      await screen.findByText("Deploys", {}, { timeout: 5000 })
    ).toBeInTheDocument();
    expect(screen.queryByText("Lead time")).not.toBeInTheDocument();

    view.rerender(
      <FrontxBoard id="board-a" read={readOf(["w1", "w2"])} range={undefined} />
    );
    expect(
      await screen.findByText("Lead time", {}, { timeout: 5000 })
    ).toBeInTheDocument();
    expect(screen.getByText("Deploys")).toBeInTheDocument();

    view.rerender(
      <FrontxBoard id="board-b" read={readOf(["w2"])} range={undefined} />
    );
    await waitFor(
      () => expect(screen.queryByText("Deploys")).not.toBeInTheDocument(),
      { timeout: 5000 }
    );
    expect(
      await screen.findByText("Lead time", {}, { timeout: 5000 })
    ).toBeInTheDocument();
    view.unmount();

    render(
      <FrontxBoard id="board-b" read={readOf(["w2"])} range={undefined} />,
      { wrapper }
    );
    expect(
      await screen.findByText("Lead time", {}, { timeout: 5000 })
    ).toBeInTheDocument();
    expect(fx.roots).toBe(1);
  }, 20_000);

  it("draws the new value of a stat whose caption follows the range in its own frame, keeps a stat over all time, and draws no board loader, when the range changes", async () => {
    const lastPeriod: DashboardWidget = {
      id: "s1",
      name: "Deploys",
      body: { type: "stat", metric: "m", value: "n", value_of: "last_period" },
      clock: { field: "day", from: "metric" },
    };
    const allTime: DashboardWidget = {
      id: "s2",
      name: "Repos",
      body: { type: "stat", metric: "m", value: "n" },
    };
    fx.parts = [METRIC_CARD_PART];
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) => {
        if (init?.method !== "POST")
          return json({ items: [lastPeriod, allTime] });
        const { range } = JSON.parse(String(init.body ?? "{}")) as {
          range?: string;
        };
        return json({
          columns: ["bucket", "n"],
          rows: [["2026-01-01", range === "PQC" ? 5 : 3]],
          periods: [
            { start: "2026-01-01", end: "2026-01-02", complete: true, row: 0 },
          ],
        });
      }
    );
    const read: DashboardRead = {
      ...readOf(["s1", "s2"]),
      body: {
        title: "Board",
        items: [{ widget: "s1" }, { widget: "s2" }],
        time_ranges: ["P30D", "PQC"],
      },
    };
    const view = render(<FrontxBoard id="board-r" read={read} range="P30D" />, {
      wrapper,
    });
    await waitFor(
      () => {
        expect(statText("Deploys")).toMatch(/: 3$/);
        expect(statText("Repos")).toMatch(/: 3$/);
      },
      { timeout: 8000 }
    );
    const title = screen.getByText("Deploys");
    const caption = statText("Deploys").replace(/: 3$/, "");
    const allTimeOutput = statOutput("Repos");
    const loads = fx.loads.length;
    fx.requests.length = 0;
    const boardLoaders = watchLoaders(outsideCells);

    view.rerender(<FrontxBoard id="board-r" read={read} range="PQC" />);
    await waitFor(() => expect(fx.loads.length).toBeGreaterThan(loads));
    await waitFor(() => expect(statText("Deploys")).toMatch(/: 5$/), {
      timeout: 8000,
    });
    boardLoaders.stop();

    expect(statText("Deploys").replace(/: 5$/, "")).not.toBe(caption);
    expect(boardLoaders.seen).toEqual([]);
    expect(screen.getByText("Deploys")).toBe(title);
    expect(statOutput("Repos")).toBe(allTimeOutput);
    expect(statText("Repos")).toMatch(/: 3$/);
    expect(fx.requests.map((path) => path.split("/").at(-2))).toEqual(["s1"]);
  }, 20_000);

  it("keeps the drawn stat on screen, busy and with no loader, until the answer for the new range draws", async () => {
    const lastPeriod: DashboardWidget = {
      id: "s1",
      name: "Deploys",
      body: { type: "stat", metric: "m", value: "n", value_of: "last_period" },
      clock: { field: "day", from: "metric" },
    };
    let answer: () => void = () => undefined;
    const answered = new Promise<void>((resolve) => {
      answer = resolve;
    });
    fx.parts = [METRIC_CARD_PART];
    fetchWithAuth.mockImplementation(
      async (_url: string, init?: RequestInit) => {
        if (init?.method !== "POST") return json({ items: [lastPeriod] });
        const { range } = JSON.parse(String(init.body ?? "{}")) as {
          range?: string;
        };
        if (range === "PQC") await answered;
        return json({
          columns: ["bucket", "n"],
          rows: [["2026-01-01", range === "PQC" ? 5 : 3]],
          periods: [
            { start: "2026-01-01", end: "2026-01-02", complete: true, row: 0 },
          ],
        });
      }
    );
    const read: DashboardRead = {
      ...readOf(["s1"]),
      body: {
        title: "Board",
        items: [{ widget: "s1" }],
        time_ranges: ["P30D", "PQC"],
      },
    };
    const busy = () =>
      screen
        .getByRole("group", { name: "Deploys" })
        .querySelector('[aria-busy="true"]');
    const firstLoaders = watchLoaders(inCells);
    const view = render(<FrontxBoard id="board-k" read={read} range="P30D" />, {
      wrapper,
    });
    await waitFor(() => expect(statText("Deploys")).toMatch(/: 3$/), {
      timeout: 8000,
    });
    firstLoaders.stop();
    const drawn = statOutput("Deploys");
    const drawnText = statText("Deploys");
    fx.requests.length = 0;
    const reloadLoaders = watchLoaders(inCells);

    view.rerender(<FrontxBoard id="board-k" read={read} range="PQC" />);
    await waitFor(() => expect(fx.requests).toHaveLength(1), {
      timeout: 8000,
    });
    await waitFor(() => expect(busy()).not.toBeNull());

    expect(statOutput("Deploys")).toBe(drawn);
    expect(statText("Deploys")).toBe(drawnText);
    expect(reloadLoaders.seen).toEqual([]);

    answer();
    await waitFor(() => expect(statText("Deploys")).toMatch(/: 5$/), {
      timeout: 8000,
    });
    reloadLoaders.stop();

    expect(firstLoaders.seen).not.toEqual([]);
    expect(reloadLoaders.seen).toEqual([]);
    expect(busy()).toBeNull();
  }, 20_000);

  it("never draws a loader in a text item, from the first frame until the widget under it settles", async () => {
    const frameless = watchLoaders(inFramelessCell);
    const read: DashboardRead = {
      ...readOf([]),
      body: {
        title: "Board",
        items: [{ text: "Notes for the team" }, { widget: "w1" }],
      },
    };

    render(<FrontxBoard id="board-t" read={read} range={undefined} />, {
      wrapper,
    });
    await waitFor(() => expect(screen.getAllByText(CANNOT)).toHaveLength(2), {
      timeout: 8000,
    });
    frameless.stop();

    expect(document.querySelector('[data-cell-frame="none"]')).not.toBeNull();
    expect(frameless.seen).toEqual([]);
  }, 20_000);

  it("words a cell that cannot be shown and its larger view as the current board does", async () => {
    render(
      <FrontxBoard id="board-c" read={readOf(["w1"])} range={undefined} />,
      { wrapper }
    );

    expect(
      await screen.findByText(
        "This widget couldn't be loaded.",
        {},
        { timeout: 8000 }
      )
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Expand Deploys" })
    ).toBeInTheDocument();
  }, 20_000);

  function showEditable(answerPut: () => Promise<Response>) {
    const read = readOf(["w1"]);
    let stored = read.body;
    const puts: unknown[] = [];
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (init?.method === "PUT") {
          const sent = JSON.parse(String(init.body)) as {
            body: DashboardRead["body"];
          };
          puts.push(sent);
          const answer = await answerPut();
          if (answer.ok) stored = sent.body;
          return answer;
        }
        const body = url.endsWith("/board-e")
          ? { name: "Board", body: stored, access: "owner" }
          : url.endsWith("/dependents")
            ? { holders: [], hidden: 0 }
            : { items: WIDGETS };
        return new Response(JSON.stringify(body), {
          headers: { "Content-Type": "application/json" },
        });
      }
    );
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false, staleTime: 60 * 60_000 },
        mutations: { retry: false },
      },
    });
    client.setQueryData(dashboardReadQuery("board-e").queryKey, read);
    function Page() {
      const { data } = useQuery(dashboardReadQuery("board-e"));
      return data ? (
        <FrontxBoard id="board-e" read={data} range={undefined} />
      ) : null;
    }
    render(
      <QueryClientProvider client={client}>
        <Page />
      </QueryClientProvider>
    );
    return puts;
  }

  async function pickFullWidth(user: ReturnType<typeof userEvent.setup>) {
    const more = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    more.focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu", { name: "More for Deploys" });
    await waitFor(() => expect(menu).toContainElement(focused()));
    await user.keyboard("{ArrowDown}{ArrowRight}");
    await waitFor(() =>
      expect(screen.getByRole("menuitemradio", { name: "Small" })).toHaveFocus()
    );
    await user.keyboard("{ArrowDown}{ArrowDown}{Enter}");
  }

  it("marks the More button as the opener of a menu, and says when that menu is open", async () => {
    showEditable(async () => new Response(null, { status: 204 }));
    const user = userEvent.setup();

    const more = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    expect(more).toHaveAttribute("aria-haspopup", "menu");
    expect(more).toHaveAttribute("aria-expanded", "false");

    await user.click(more);
    await screen.findByRole("menu", { name: "More for Deploys" });

    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "More for Deploys" })
      ).toHaveAttribute("aria-expanded", "true")
    );
  }, 20_000);

  it("keeps the cell and the focus on its More button while a resize saves, fails and the board is put back", async () => {
    let refuse: (answer: Response) => void = () => undefined;
    const refused = new Promise<Response>((resolve) => {
      refuse = resolve;
    });
    const puts = showEditable(() => refused);
    const user = userEvent.setup();
    const more = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    const item = more.closest("[data-fx-grid-item]");
    const placed = item?.getAttribute("style");

    await pickFullWidth(user);
    await waitFor(() => expect(puts).toHaveLength(1));
    await waitFor(() => expect(item?.getAttribute("style")).not.toBe(placed), {
      timeout: 5000,
    });
    expect(more).toHaveFocus();

    refuse(new Response(JSON.stringify({}), { status: 500 }));

    await waitFor(() => expect(item?.getAttribute("style")).toBe(placed), {
      timeout: 5000,
    });
    expect(screen.getByRole("button", { name: "More for Deploys" })).toBe(more);
    expect(more).toHaveFocus();
  }, 20_000);

  function showBoards(boards: Record<string, string[]>, first: string) {
    const stored = new Map(
      Object.entries(boards).map(([id, widgets]) => [id, readOf(widgets)])
    );
    let widgets = WIDGETS;
    const puts: string[] = [];
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        const board = [...stored.keys()].find((id) => url.endsWith(`/${id}`));
        const widget = widgets.find((one) =>
          url.endsWith(`/widgets/${one.id}`)
        );
        if (init?.method === "PUT") {
          puts.push(url);
          const { body } = JSON.parse(String(init.body)) as {
            body: DashboardRead["body"] & DashboardWidget["body"];
          };
          if (board) stored.set(board, { ...stored.get(board)!, body });
          widgets = widgets.map((one) =>
            one === widget ? { ...one, body } : one
          );
          return new Response(null, { status: 204 });
        }
        if (board) return json(stored.get(board));
        if (widget) return json(widget);
        if (url.endsWith("/dependents"))
          return json({ holders: [], hidden: 0 });
        return json({ items: widgets });
      }
    );
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false, staleTime: 60 * 60_000 },
        mutations: { retry: false },
      },
    });
    for (const [id, read] of stored)
      client.setQueryData(dashboardReadQuery(id).queryKey, read);
    function Page({ id }: { id: string }) {
      const { data } = useQuery(dashboardReadQuery(id));
      return data ? (
        <FrontxBoard id={id} read={data} range={undefined} />
      ) : null;
    }
    const view = render(
      <QueryClientProvider client={client}>
        <Page id={first} />
      </QueryClientProvider>
    );
    const open = (id: string) =>
      view.rerender(
        <QueryClientProvider client={client}>
          <Page id={id} />
        </QueryClientProvider>
      );
    return { puts, open };
  }

  async function pickChart(
    user: ReturnType<typeof userEvent.setup>,
    chart: string
  ) {
    const more = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    more.focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu", { name: "More for Deploys" });
    await waitFor(() => expect(menu).toContainElement(focused()));
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowRight}");
    await waitFor(() =>
      expect(focused()).toHaveAttribute("role", "menuitemradio")
    );
    await waitFor(() =>
      expect(screen.getByRole("menuitemradio", { name: chart })).toBeEnabled()
    );
    for (let step = 0; step < 12; step += 1) {
      if (focused() === screen.getByRole("menuitemradio", { name: chart }))
        break;
      await user.keyboard("{ArrowDown}");
    }
    await user.keyboard("{Enter}");
  }

  it.each([
    [
      "on another control",
      () => {
        const elsewhere = document.createElement("button");
        document.body.append(elsewhere);
        elsewhere.focus();
        return elsewhere;
      },
    ],
    [
      "on the page",
      () => {
        focused()?.blur();
        return document.body;
      },
    ],
  ])(
    "leaves the focus %s when another board opens after a resize",
    async (_where, moveFocus) => {
      const { open } = showBoards(
        { "board-m": ["w1"], "board-n": ["w2"] },
        "board-m"
      );
      const user = userEvent.setup();
      const more = await screen.findByRole(
        "button",
        { name: "More for Deploys" },
        { timeout: 5000 }
      );
      const item = more.closest("[data-fx-grid-item]");
      const placed = item?.getAttribute("style");
      await pickFullWidth(user);
      await waitFor(
        () => expect(item?.getAttribute("style")).not.toBe(placed),
        { timeout: 5000 }
      );
      const left = moveFocus();

      open("board-n");

      expect(
        await screen.findByRole(
          "button",
          { name: "More for Lead time" },
          { timeout: 5000 }
        )
      ).toBeInTheDocument();
      expect(left).toHaveFocus();
      if (left !== document.body) left.remove();
    },
    20_000
  );

  it("gives the focus to the new More button when a chart kind of another FrontX type draws the first cell again, and keeps the other cells", async () => {
    const { puts } = showBoards({ "board-y": ["w1", "w2"] }, "board-y");
    const user = userEvent.setup();
    const before = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    const other = screen.getByText("Lead time");

    await pickChart(user, "Pie");

    await waitFor(() =>
      expect(puts).toEqual([expect.stringMatching(/\/widgets\/w1$/)])
    );
    await waitFor(
      () => {
        const more = screen.getByRole("button", { name: "More for Deploys" });
        expect(more).not.toBe(before);
        expect(more).toHaveFocus();
      },
      { timeout: 5000 }
    );
    expect(screen.getByText("Lead time")).toBe(other);
  }, 20_000);

  it("gives the focus to no More button of a board that opens while a chart kind change of the board before still loads", async () => {
    const { open } = showBoards(
      { "board-p": ["w1"], "board-q": ["w2"] },
      "board-p"
    );
    const user = userEvent.setup();
    await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    let release: () => void = () => undefined;
    fx.gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    await pickChart(user, "Pie");
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "More for Deploys" })
      ).toBeNull()
    );
    open("board-q");
    release();

    const more = await screen.findByRole(
      "button",
      { name: "More for Lead time" },
      { timeout: 5000 }
    );
    expect(more).not.toHaveFocus();
  }, 20_000);

  it("resizes a widget by keyboard from the More button in its cell, and gives the focus back to that button", async () => {
    const read = readOf(["w1"]);
    let stored = read.body;
    const puts: unknown[] = [];
    fetchWithAuth.mockImplementation(
      async (url: string, init?: RequestInit) => {
        if (init?.method === "PUT") {
          const sent = JSON.parse(String(init.body)) as {
            body: DashboardRead["body"];
          };
          puts.push(sent);
          stored = sent.body;
          return new Response(null, { status: 204 });
        }
        const body = url.endsWith("/board-k")
          ? { name: "Board", body: stored, access: "owner" }
          : url.endsWith("/dependents")
            ? { holders: [], hidden: 0 }
            : { items: WIDGETS };
        return new Response(JSON.stringify(body), {
          headers: { "Content-Type": "application/json" },
        });
      }
    );
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(dashboardReadQuery("board-k").queryKey, read);
    function Page() {
      const { data } = useQuery(dashboardReadQuery("board-k"));
      return data ? (
        <FrontxBoard id="board-k" read={data} range={undefined} />
      ) : null;
    }
    render(
      <QueryClientProvider client={client}>
        <Page />
      </QueryClientProvider>
    );
    const user = userEvent.setup();

    const more = await screen.findByRole(
      "button",
      { name: "More for Deploys" },
      { timeout: 5000 }
    );
    more.focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu", { name: "More for Deploys" });
    await waitFor(() => expect(menu).toContainElement(focused()));
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "Size" })).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() =>
      expect(screen.getByRole("menuitemradio", { name: "Small" })).toHaveFocus()
    );
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(
      screen.getByRole("menuitemradio", { name: "Full width" })
    ).toHaveFocus();
    await user.keyboard("{Enter}");

    await waitFor(() =>
      expect(puts).toEqual([
        {
          name: "Board",
          body: { title: "Board", items: [{ widget: "w1", size: "large" }] },
        },
      ])
    );
    await waitFor(
      () =>
        expect(
          screen.getByRole("button", { name: "More for Deploys" })
        ).toHaveFocus(),
      { timeout: 5000 }
    );
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  }, 20_000);
});

const focused = () => document.activeElement as HTMLElement | null;
