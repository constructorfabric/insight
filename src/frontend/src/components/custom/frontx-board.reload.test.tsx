import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { DashboardRead, DashboardWidget } from "@/api/custom-client";
import FrontxBoard from "@/components/custom/frontx-board";
import { dashboardReadQuery } from "@/queries/custom";
import { wrapper } from "@/test/alerts";

const fx = vi.hoisted(() => ({ roots: 0 }));

vi.mock("@gears-frontx/frontx-dashboard-root", async (importOriginal) => {
  const real =
    await importOriginal<
      typeof import("@gears-frontx/frontx-dashboard-root")
    >();
  return {
    ...real,
    DashboardRoot: class extends real.DashboardRoot {
      constructor(
        ...options: ConstructorParameters<typeof real.DashboardRoot>
      ) {
        super(...options);
        fx.roots += 1;
      }
    },
    loadWidgetParts: vi.fn(async () => []),
  };
});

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

beforeEach(() => {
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

  it("gives the focus back to the More button when a resize fails and the board is put back", async () => {
    let refuse: (answer: Response) => void = () => undefined;
    const refused = new Promise<Response>((resolve) => {
      refuse = resolve;
    });
    const puts = showEditable(() => refused);
    const user = userEvent.setup();

    await pickFullWidth(user);
    await waitFor(() => expect(puts).toHaveLength(1));
    await waitFor(
      () =>
        expect(
          screen.getByRole("button", { name: "More for Deploys" })
        ).toHaveFocus(),
      { timeout: 5000 }
    );
    const drawnWhileSaving = screen.getByRole("button", {
      name: "More for Deploys",
    });

    refuse(new Response(JSON.stringify({}), { status: 500 }));

    await waitFor(
      () => {
        const more = screen.getByRole("button", { name: "More for Deploys" });
        expect(more).not.toBe(drawnWhileSaving);
        expect(more).toHaveFocus();
      },
      { timeout: 5000 }
    );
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
