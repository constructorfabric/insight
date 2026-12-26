import { useRouterState } from "@tanstack/react-router";

import { normalizePersonId } from "@/lib/metrics/entity";
import { isDashboardPage, keysReadByPath } from "@/lib/portal/portal-page-search";
import {
  dashboardTableSearch,
  isDashboardTableKey,
  validatePortalSearch,
} from "@/lib/portal/portal-search";
import type { PeriodValue } from "@/types/insight";

export interface StoredChoices {
  period?: PeriodValue;
  from?: string;
  to?: string;
  slice?: string;
  team?: string;
  pages?: Record<string, Record<string, string>>;
}

const PERIODS = new Set<PeriodValue>(["week", "month", "quarter", "year"]);

function storageKey(personId: string): string {
  return `insight.choices.${normalizePersonId(personId)}`;
}

function visitKey(personId: string, path: string): string {
  return `insight.visit.${normalizePersonId(personId)}.${pageKey(path)}`;
}

function localStore(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

function sessionStore(): Storage | null {
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

function readJson(store: Storage | null, key: string): unknown {
  if (!store) return null;
  try {
    const raw = store.getItem(key);
    return raw ? (JSON.parse(raw) as unknown) : null;
  } catch {
    return null;
  }
}

function writeJson(store: Storage | null, key: string, value: unknown): void {
  if (!store) return;
  try {
    store.setItem(key, JSON.stringify(value));
  } catch {
    return;
  }
}

function storedPages(raw: unknown): Record<string, Record<string, string>> | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const pages: Record<string, Record<string, string>> = {};
  for (const [page, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!value || typeof value !== "object" || Array.isArray(value)) continue;
    const next: Record<string, string> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      if (typeof entry === "string" && entry !== "") next[key] = entry;
    }
    pages[page] = next;
  }
  return pages;
}

export function usePagePath(): string {
  return useRouterState({ select: (state) => state.location.pathname });
}

export function pageKey(pathname: string): string {
  const path = pathname.length > 1 && pathname.endsWith("/") ? pathname.slice(0, -1) : pathname;
  if (path === "/people/work-profiles" || path.endsWith("/work-profile")) return "work-profiles";
  if (/\/team\/roster$/.test(path) || /\/people\/(?:team|[^/]+\/team)$/.test(path)) {
    return path.endsWith("/roster") ? "roster" : "my-team";
  }
  if (path.endsWith("/team/metrics") || path === "/people/team/metrics") return "metrics";
  if (path.endsWith("/over-time")) return "over-time";
  if (path.startsWith("/reports")) return "reports";
  if (path === "/dashboards" || path.startsWith("/dashboards/folders/")) return "dashboards";
  if (path === "/dashboards/metrics") return "metric-list";
  if (path === "/dashboards/widgets") return "widget-list";
  if (path === "/dashboards/datasets") return "dataset-list";
  if (path === "/dashboards/alerts") return "alert-list";
  if (path.startsWith("/dashboards/datasets/")) return "dataset-records";
  if (path.startsWith("/dashboards/metrics/")) return "metric-page";
  if (path.startsWith("/dashboards/widgets/")) return "widget-page";
  if (path === "/manage/usage") return "platform-usage";
  if (path.startsWith("/manage/identities")) return "identities";
  if (path.startsWith("/explore/ai")) return "aicost";
  if (path.startsWith("/explore")) return "explore";
  if (path.startsWith("/home")) return "home";
  if (path.startsWith("/people/")) return "person";
  return path;
}

export function readStoredChoices(personId: string | null): StoredChoices {
  if (!personId) return {};
  const raw = readJson(localStore(), storageKey(personId));
  if (!raw || typeof raw !== "object") return {};
  const value = raw as StoredChoices;
  return {
    period: value.period && PERIODS.has(value.period) ? value.period : undefined,
    from: typeof value.from === "string" ? value.from : undefined,
    to: typeof value.to === "string" ? value.to : undefined,
    slice: typeof value.slice === "string" ? value.slice : undefined,
    team: typeof value.team === "string" ? normalizePersonId(value.team) : undefined,
    pages: storedPages(value.pages),
  };
}

export function rememberChoice(
  personId: string | null,
  key: string,
  value: string | undefined,
  page?: string,
): void {
  if (!personId) return;
  const current = readStoredChoices(personId);
  if (page) {
    const pages = { ...(current.pages ?? {}) };
    const nextPage = { ...(pages[page] ?? {}) };
    if (value == null || value === "") delete nextPage[key];
    else nextPage[key] = value;
    pages[page] = nextPage;
    writeJson(localStore(), storageKey(personId), { ...current, pages });
    return;
  }
  const next = { ...current };
  if (value == null || value === "") delete next[key as keyof StoredChoices];
  else (next as Record<string, unknown>)[key] = value;
  writeJson(localStore(), storageKey(personId), next);
}

export function rememberVisitSearch(personId: string | null, path: string, q: string): void {
  if (!personId) return;
  const store = sessionStore();
  if (!store) return;
  try {
    if (q) store.setItem(visitKey(personId, path), q);
    else store.removeItem(visitKey(personId, path));
  } catch {
    return;
  }
}

export function readVisitSearch(personId: string | null, path: string): string | undefined {
  if (!personId) return undefined;
  const store = sessionStore();
  if (!store) return undefined;
  try {
    return store.getItem(visitKey(personId, path)) ?? undefined;
  } catch {
    return undefined;
  }
}

export function forgetStoredTeam(personId: string | null): void {
  rememberChoice(personId, "team", undefined);
}

export function storedSearchForPath(
  pathname: string,
  personId: string | null,
  visible?: ReadonlySet<string>,
  known?: { roles?: ReadonlySet<string>; metrics?: ReadonlySet<string> },
): Record<string, unknown> {
  const stored = readStoredChoices(personId);
  const allowed = new Set(keysReadByPath(pathname));
  const next: Record<string, unknown> = {};
  const usage = pageKey(pathname) === "platform-usage";
  if (!usage && allowed.has("period") && stored.period) next.period = stored.period;
  if (!usage && allowed.has("from") && stored.from && stored.to) {
    next.from = stored.from;
    next.to = stored.to;
  }
  if (allowed.has("slice") && stored.slice) next.slice = stored.slice;
  if (
    allowed.has("scope") &&
    stored.team &&
    personId &&
    stored.team !== normalizePersonId(personId) &&
    visible !== undefined &&
    visible.has(stored.team)
  ) {
    next.scope = stored.team;
  }
  const page = stored.pages?.[pageKey(pathname)] ?? {};
  const parsed = validatePortalSearch({ ...page, tag: storedTag(page.tag) });
  for (const key of allowed) {
    const value = parsed[key as keyof typeof parsed];
    if (value === undefined || value === "") continue;
    if (key === "role" && typeof value === "string" && known?.roles && !known.roles.has(value)) {
      continue;
    }
    if (key === "metrics" && typeof value === "string" && known?.metrics) {
      if (value === "none") {
        next.metrics = value;
        continue;
      }
      const kept = value.split(",").filter((entry) => known.metrics?.has(entry));
      if (kept.length === 0) continue;
      next.metrics = kept.join(",");
      continue;
    }
    next[key] = value;
  }
  const visit = readVisitSearch(personId, pathname);
  if (visit && allowed.has("q")) next.q = visit;
  if (visit && allowed.has("find")) next.find = visit;
  if (isDashboardPage(pathname.length > 1 && pathname.endsWith("/") ? pathname.slice(0, -1) : pathname)) {
    for (const [key, value] of Object.entries(dashboardTableSearch(page))) {
      if (key.startsWith("sort.")) next[key] = value;
    }
    for (const [key, value] of Object.entries(readTableVisitSearches(personId, pathname))) {
      next[key] = value;
    }
  }
  return next;
}

function tableVisitKey(personId: string, path: string): string {
  return `${visitKey(personId, path)}.tables`;
}

export function rememberTableVisitSearch(
  personId: string | null,
  path: string,
  table: string,
  q: string,
): void {
  if (!personId) return;
  const store = sessionStore();
  if (!store) return;
  try {
    const current = readTableVisitSearches(personId, path);
    const key = `q.${table}`;
    if (q) current[key] = q;
    else delete current[key];
    if (Object.keys(current).length === 0) store.removeItem(tableVisitKey(personId, path));
    else store.setItem(tableVisitKey(personId, path), JSON.stringify(current));
  } catch {
    return;
  }
}

export function readTableVisitSearches(
  personId: string | null,
  path: string,
): Record<string, string> {
  if (!personId) return {};
  const store = sessionStore();
  if (!store) return {};
  try {
    const raw = store.getItem(tableVisitKey(personId, path));
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const next: Record<string, string> = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (isDashboardTableKey(key) && key.startsWith("q.") && typeof value === "string" && value) {
        next[key] = value;
      }
    }
    return next;
  } catch {
    return {};
  }
}

function storedTag(value: string | undefined): string[] | undefined {
  if (!value) return undefined;
  if (value.startsWith("[")) {
    try {
      const parsed = JSON.parse(value) as unknown;
      if (Array.isArray(parsed) && parsed.every((item) => typeof item === "string" && item !== "")) {
        return parsed.length > 0 ? parsed : undefined;
      }
    } catch {
      return undefined;
    }
  }
  return [value];
}

export function storedPeopleTeam(
  personId: string | null,
  visible?: ReadonlySet<string>,
): string | undefined {
  const team = readStoredChoices(personId).team;
  if (!team || !personId) return undefined;
  if (team === normalizePersonId(personId)) return team;
  if (visible === undefined) return undefined;
  return visible.has(team) ? team : undefined;
}
