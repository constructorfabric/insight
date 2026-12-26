import { useEffect } from "react";

import type { DashboardWidget } from "@/api/custom-client";
import { useViewer } from "@/auth";
import { orderedThenCapped, orderFromSort, sortFromOrder } from "@/lib/custom/row-order";
import {
  pageKey,
  rememberChoice,
  rememberTableVisitSearch,
} from "@/lib/portal/portal-choices";
import type { PortalSearchPatch } from "@/lib/portal/portal-search";

const TABLE_ROWS = 500;

let tableSearch: Record<string, unknown> = {};

export function setDashboardTableSearch(search: Record<string, unknown>): void {
  tableSearch = search;
}

export function dashboardTableChoice(widgetId: string): {
  sort: string | undefined;
  q: string | undefined;
} {
  const sortKey = tableSortKey(widgetId);
  const searchKey = tableSearchKey(widgetId);
  const fromStore = {
    sort: typeof tableSearch[sortKey] === "string" ? tableSearch[sortKey] : undefined,
    q: typeof tableSearch[searchKey] === "string" ? tableSearch[searchKey] : undefined,
  };
  if (fromStore.sort || fromStore.q) return fromStore;
  if (typeof window === "undefined") return fromStore;
  const params = new URLSearchParams(window.location.search);
  return {
    sort: params.get(sortKey) ?? undefined,
    q: params.get(searchKey) ?? undefined,
  };
}

export function tableSortKey(widgetId: string): string {
  return `sort.${widgetId}`;
}

export function tableSearchKey(widgetId: string): string {
  return `q.${widgetId}`;
}

export function sortTableRows(
  rows: readonly unknown[][],
  columns: readonly string[],
  sort: string | undefined,
): unknown[][] {
  const order = orderFromSort(sort, columns);
  return [...orderedThenCapped(rows, order, TABLE_ROWS)];
}

export function filterTableRows(
  rows: readonly unknown[][],
  q: string | undefined,
): unknown[][] {
  const needle = q?.trim().toLowerCase();
  if (!needle) return [...rows];
  return rows.filter((row) =>
    row.some((cell) => cellText(cell).toLowerCase().includes(needle)),
  );
}

function cellText(cell: unknown): string {
  if (cell == null) return "";
  if (typeof cell === "object" && "text" in cell && typeof cell.text === "string") {
    return cell.text;
  }
  return String(cell);
}

export function sortFromHeader(
  column: number,
  direction: string | null,
  columns: readonly string[],
): string | undefined {
  if (direction !== "ascending" && direction !== "descending") return undefined;
  return sortFromOrder({ column, direction }, columns);
}

function rootsOf(host: ParentNode): ParentNode[] {
  const roots: ParentNode[] = [host];
  if (host instanceof Element && host.shadowRoot) roots.push(host.shadowRoot);
  for (const node of host.querySelectorAll("*")) {
    if (node.shadowRoot) roots.push(node.shadowRoot);
  }
  return roots;
}

export function tableChoicesIn(host: ParentNode): Array<{
  title: string;
  sort: string | undefined;
  q: string;
  columns: string[];
}> {
  const found: Array<{ title: string; sort: string | undefined; q: string; columns: string[] }> = [];
  for (const root of rootsOf(host)) {
    const table = root.querySelector("table");
    if (!table) continue;
    const headers = [...table.querySelectorAll("th")].filter(
      (header) => header.textContent?.trim() !== "#",
    );
    const columns = headers.map((header, index) => header.textContent?.trim() || `c${index}`);
    const sorted = headers.findIndex((header) => {
      const direction = header.getAttribute("aria-sort");
      return direction === "ascending" || direction === "descending";
    });
    const direction = sorted >= 0 ? headers[sorted]?.getAttribute("aria-sort") ?? null : null;
    const search = root.querySelector("input");
    const frame = host instanceof Element ? host : null;
    const title =
      frame?.querySelector("[data-cell-title]")?.textContent?.trim() ??
      table.getAttribute("aria-label") ??
      "";
    found.push({
      title,
      sort: sorted >= 0 ? sortFromHeader(sorted, direction, columns) : undefined,
      q: search instanceof HTMLInputElement ? search.value : "",
      columns,
    });
  }
  return found;
}

export function useDashboardTableUrl(
  host: HTMLElement | null,
  widgets: readonly DashboardWidget[],
  path: string,
  search: Record<string, unknown>,
  setSearch: (patch: PortalSearchPatch, opts?: { replace?: boolean }) => void,
): void {
  const { personId } = useViewer();
  setDashboardTableSearch(search);

  useEffect(() => {
    if (!host) return;
    let restoring = false;
    const tables = () =>
      widgets.filter((widget) => widget.body.type === "table");
    const frameOf = (widget: DashboardWidget) => {
      const title = widget.body.title ?? widget.name;
      return [...host.querySelectorAll("[data-cell-frame]")].find(
        (frame) => frame.getAttribute("aria-label") === title,
      );
    };
    const write = () => {
      if (restoring) return;
      const patch: Record<string, string | undefined> = {};
      for (const widget of tables()) {
        const frame = frameOf(widget);
        if (!frame) continue;
        const choice = tableChoicesIn(frame)[0];
        if (!choice) continue;
        const sortKey = tableSortKey(widget.id);
        const searchKey = tableSearchKey(widget.id);
        patch[sortKey] = choice.sort;
        patch[searchKey] = choice.q || undefined;
        rememberChoice(personId, sortKey, choice.sort, pageKey(path));
        rememberTableVisitSearch(personId, path, widget.id, choice.q);
      }
      if (Object.keys(patch).length > 0) setSearch(patch, { replace: true });
    };
    const restore = () => {
      restoring = true;
      for (const widget of tables()) {
        const frame = frameOf(widget);
        if (!frame) continue;
        const chosen = dashboardTableChoice(widget.id);
        for (const root of rootsOf(frame)) {
          const input = root.querySelector("input");
          if (input instanceof HTMLInputElement && chosen.q && input.value !== chosen.q) {
            input.value = chosen.q;
            input.dispatchEvent(new Event("input", { bubbles: true }));
          }
        }
      }
      restoring = false;
    };
    const attached = new WeakSet<ParentNode>();
    const listen = () => {
      for (const root of rootsOf(host)) {
        if (attached.has(root)) continue;
        attached.add(root);
        root.addEventListener("input", write);
        root.addEventListener("click", write);
      }
    };
    const observer = new MutationObserver(() => {
      listen();
      restore();
    });
    observer.observe(host, { subtree: true, attributes: true, childList: true });
    listen();
    restore();
    return () => {
      observer.disconnect();
    };
  }, [host, widgets, personId, path, setSearch, search]);
}

export function dashboardPathSearch(): {
  path: string;
  search: Record<string, unknown>;
} {
  if (typeof window === "undefined") return { path: "", search: {} };
  return {
    path: window.location.pathname,
    search: Object.fromEntries(new URLSearchParams(window.location.search)),
  };
}
