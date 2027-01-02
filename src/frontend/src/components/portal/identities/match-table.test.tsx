// @vitest-environment jsdom
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import i18n from "@/i18n";
import { matchRow } from "@/lib/identities/match-rows";
import { reviewRows } from "@/lib/identities/review-rows";

const shell = vi.hoisted(() => ({ layout: "phone" as "phone" | "wide" }));
vi.mock("@/lib/portal/use-shell-layout", () => ({ useShellLayout: () => shell.layout }));
vi.mock("@/queries/identity-resolution", async (importOriginal) =>
  (await import("@/test/identity-workbench")).identityQueriesMock(importOriginal),
);

import { item } from "@/test/identity-workbench";

import { MatchTable } from "./match-table";

// INVARIANT: taller than the overscan, so rows placed without the content above them are not drawn.
const ROWS_TOP_PX = 2000;
const PAGE_HEIGHT_PX = 812;
const STACKED_ROW_PX = 93;
const FOOTER_PX = 45;

const rows = reviewRows(
  Array.from({ length: 60 }, (_, index) => item({ account_id: `acct-${index}`, email: `user${index}@example.com` })),
).map((row) => matchRow(row, undefined, i18n.t));

const scrollTo = vi.fn<(options: ScrollToOptions) => void>();
let pageScroll = 0;

function onPhonePage(footer: React.ReactNode = null) {
  return (
    <div data-testid="page" style={{ overflowY: "auto" }}>
      <MatchTable
        label="Accounts"
        rows={rows}
        running={false}
        deciding={null}
        onPick={vi.fn()}
        onDecide={vi.fn()}
        onOpen={vi.fn()}
        footer={footer}
      />
    </div>
  );
}

function renderOnPhonePage() {
  return render(onPhonePage());
}

const isPage = (element: Element) => element instanceof HTMLElement && element.dataset.testid === "page";
const rect = (top: number) => ({ top, bottom: top, left: 0, right: 0, width: 0, height: 0, x: 0, y: top }) as DOMRect;

describe("MatchTable on a phone", () => {
  beforeEach(() => {
    scrollTo.mockReset();
    pageScroll = 0;
    Object.defineProperty(HTMLElement.prototype, "scrollTo", { value: scrollTo, configurable: true });
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
      return isPage(this) ? PAGE_HEIGHT_PX : 0;
    });
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(function (this: HTMLElement) {
      return isPage(this) ? ROWS_TOP_PX + rows.length * STACKED_ROW_PX : 0;
    });
    vi.spyOn(Element.prototype, "scrollTop", "get").mockImplementation(function (this: Element) {
      return isPage(this) ? pageScroll : 0;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      if (this.tagName === "TR") return STACKED_ROW_PX;
      return this.querySelector("[data-testid=bar]") ? FOOTER_PX : 0;
    });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return rect(this.tagName === "TBODY" ? ROWS_TOP_PX - pageScroll : 0);
    });
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "scrollTo");
    shell.layout = "phone";
  });

  it.each([0, 150])("leaves the page at %i px when the table mounts below other content", (scrolled) => {
    pageScroll = scrolled;
    renderOnPhonePage();

    const moves = scrollTo.mock.calls.map(([options]) => options.top).filter((top) => top !== scrolled);
    expect(moves, `the page must stay at ${scrolled} px`).toEqual([]);
  });

  it("shows the rows the page scroll brings into view, below the content above them", () => {
    renderOnPhonePage();
    const page = screen.getByTestId("page");

    pageScroll = ROWS_TOP_PX + 30 * STACKED_ROW_PX;
    fireEvent.scroll(page);

    const shown = screen.getAllByRole("row").flatMap((row) => row.dataset.index ?? []);
    expect(shown, "row 30 is at the top of the page").toContain("30");
    expect(shown, "rows far above the page are not drawn").not.toContain("5");
  });

  it("keeps a control that takes the focus above the footer, while the footer shows", () => {
    const view = render(onPhonePage());
    const page = screen.getByTestId("page");
    expect(page.style.scrollPaddingBottom).toBe("");

    view.rerender(onPhonePage(<span data-testid="bar">2 selected</span>));
    expect(page.style.scrollPaddingBottom).toBe(`${FOOTER_PX}px`);

    view.rerender(onPhonePage());
    expect(page.style.scrollPaddingBottom).toBe("");
  });

  it("pads the page by the footer's height as the footer wraps, and drops the pad once the screen widens", () => {
    const observers: { callback: ResizeObserverCallback; targets: Element[] }[] = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        targets: Element[] = [];
        callback: ResizeObserverCallback;
        constructor(callback: ResizeObserverCallback) {
          this.callback = callback;
          observers.push(this);
        }
        observe(target: Element) {
          this.targets.push(target);
        }
        unobserve() {}
        disconnect() {}
      },
    );
    let footerPx = FOOTER_PX;
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      if (this.tagName === "TR") return STACKED_ROW_PX;
      return this.querySelector("[data-testid=bar]") ? footerPx : 0;
    });
    const bar = <span data-testid="bar">2 selected</span>;
    const view = render(onPhonePage(bar));
    const page = screen.getByTestId("page");
    const footer = screen.getByTestId("bar").parentElement!;
    expect(page.style.scrollPaddingBottom).toBe(`${FOOTER_PX}px`);

    footerPx = 2 * FOOTER_PX;
    act(() => {
      for (const observer of observers.filter(({ targets }) => targets.includes(footer))) {
        observer.callback([], observer as unknown as ResizeObserver);
      }
    });
    expect(page.style.scrollPaddingBottom).toBe(`${2 * FOOTER_PX}px`);

    shell.layout = "wide";
    view.rerender(onPhonePage(bar));
    expect(page.style.scrollPaddingBottom).toBe("");
  });
});

describe("MatchTable across the phone breakpoint", () => {
  const scrolled = new Map<Element, number>();
  const writes: { to: Element; top: number | undefined }[] = [];
  const tableBox = () => screen.getByRole("table").parentElement!;

  beforeEach(() => {
    scrolled.clear();
    writes.length = 0;
    Object.defineProperty(HTMLElement.prototype, "scrollTo", {
      configurable: true,
      value(this: HTMLElement, options: ScrollToOptions) {
        writes.push({ to: this, top: options.top });
      },
    });
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(PAGE_HEIGHT_PX);
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(ROWS_TOP_PX + rows.length * STACKED_ROW_PX);
    vi.spyOn(Element.prototype, "scrollTop", "get").mockImplementation(function (this: Element) {
      return scrolled.get(this) ?? 0;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(STACKED_ROW_PX);
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const page = this.ownerDocument.querySelector("[data-testid=page]");
      return rect(this.tagName === "TBODY" ? ROWS_TOP_PX - (page ? (scrolled.get(page) ?? 0) : 0) : 0);
    });
  });
  afterEach(() => {
    vi.restoreAllMocks();
    Reflect.deleteProperty(HTMLElement.prototype, "scrollTo");
    shell.layout = "phone";
  });

  const movesOf = (scroller: Element) =>
    writes.filter(({ to, top }) => to === scroller && top !== (scrolled.get(scroller) ?? 0));

  it("leaves the page where it is when the table box was scrolled and the screen narrows", () => {
    shell.layout = "wide";
    const view = renderOnPhonePage();
    scrolled.set(tableBox(), 30 * STACKED_ROW_PX);
    fireEvent.scroll(tableBox());

    shell.layout = "phone";
    view.rerender(onPhonePage());

    expect(movesOf(screen.getByTestId("page")), "the page keeps its own offset").toEqual([]);
  });

  it("leaves the table box where it is when the page was scrolled and the screen widens", () => {
    const view = renderOnPhonePage();
    const page = screen.getByTestId("page");
    scrolled.set(page, ROWS_TOP_PX + 30 * STACKED_ROW_PX);
    fireEvent.scroll(page);

    shell.layout = "wide";
    view.rerender(onPhonePage());

    expect(movesOf(tableBox()), "the table box keeps its own offset").toEqual([]);
  });
});
