import { useRouterState } from "@tanstack/react-router";

import { toInterval } from "@/lib/custom/time-range";
import { normalizePersonId } from "@/lib/metrics/entity";
import type { KnownChoices } from "@/lib/portal/known-choices";
import { keysReadByPath, teamPersonOnPath } from "@/lib/portal/portal-page-search";
import { validatePortalSearch } from "@/lib/portal/portal-search";
import type { PeriodValue } from "@/types/insight";

export interface StoredChoices {
  period?: PeriodValue;
  from?: string;
  to?: string;
  slice?: string;
  team?: string;
  direct?: string;
  pages?: Record<string, Record<string, string>>;
}

const PERIODS = new Set<PeriodValue>(["week", "month", "quarter", "year"]);

const TAB_ONLY_KEYS = new Set([
  "from",
  "to",
  "change",
  "members",
  "compare",
  "tag",
  "src",
  "kind",
]);

const TEAM_KEYS = new Set(["members", "compare"]);

type ChoiceLife = "browser" | "tab";

function lifeOf(key: string, value?: string): ChoiceLife {
  if (TAB_ONLY_KEYS.has(key)) return "tab";
  return key === "range" && value && toInterval(value) ? "tab" : "browser";
}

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

function storeOf(life: ChoiceLife): Storage | null {
  return life === "tab" ? sessionStore() : localStore();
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

function storedPages(
  raw: unknown,
  life: ChoiceLife,
): Record<string, Record<string, string>> | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const pages: Record<string, Record<string, string>> = {};
  for (const [page, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!value || typeof value !== "object" || Array.isArray(value)) continue;
    const next: Record<string, string> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      if (typeof entry === "string" && entry !== "" && lifeOf(key, entry) === life) {
        next[key] = entry;
      }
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
  if (path.endsWith("/team/metrics") || path.endsWith("/team/over-time")) return "metrics";
  if (path.startsWith("/reports")) return "reports";
  if (path === "/dashboards" || path.startsWith("/dashboards/folders/")) return "dashboards";
  if (path === "/dashboards/metrics") return "metric-list";
  if (path === "/dashboards/widgets") return "widget-list";
  if (path === "/dashboards/datasets") return "dataset-list";
  if (path === "/dashboards/alerts") return "alert-list";
  if (path === "/manage/usage") return "platform-usage";
  if (path.startsWith("/manage/identities")) return "identities";
  if (path.startsWith("/explore/ai")) return "aicost";
  if (path.startsWith("/explore")) return "explore";
  if (path.startsWith("/home")) return "home";
  if (path.startsWith("/people/")) return "person";
  return path;
}

function choicePage(key: string, path: string): string {
  const team = TEAM_KEYS.has(key) ? teamPersonOnPath(path) : undefined;
  return team ? `${pageKey(path)}/${normalizePersonId(team)}` : pageKey(path);
}

function readChoices(personId: string, life: ChoiceLife): StoredChoices {
  const raw = readJson(storeOf(life), storageKey(personId));
  if (!raw || typeof raw !== "object") return {};
  const { pages, ...shared } = raw as Record<string, unknown>;
  const own = Object.entries(shared).filter(
    ([key, value]) => typeof value === "string" && lifeOf(key) === life,
  );
  return { ...Object.fromEntries(own), pages: storedPages(pages, life) };
}

function joinPages(
  kept: StoredChoices["pages"],
  tab: StoredChoices["pages"],
): StoredChoices["pages"] {
  if (!kept || !tab) return kept ?? tab;
  const joined = { ...kept };
  for (const [page, choices] of Object.entries(tab)) {
    joined[page] = { ...joined[page], ...choices };
  }
  return joined;
}

export function readStoredChoices(personId: string | null): StoredChoices {
  if (!personId) return {};
  const kept = readChoices(personId, "browser");
  const tab = readChoices(personId, "tab");
  return {
    period: kept.period && PERIODS.has(kept.period) ? kept.period : undefined,
    from: tab.from,
    to: tab.to,
    slice: kept.slice,
    team: kept.team && normalizePersonId(kept.team),
    direct: kept.direct && normalizePersonId(kept.direct),
    pages: joinPages(kept.pages, tab.pages),
  };
}

export function rememberChoice(
  personId: string | null,
  key: string,
  value: string | undefined,
  page?: string,
): void {
  if (!personId) return;
  const life = lifeOf(key, value);
  if (key === "range" && life === "browser") writeChoice(personId, "tab", key, undefined, page);
  writeChoice(personId, life, key, value, page);
}

function writeChoice(
  personId: string,
  life: ChoiceLife,
  key: string,
  value: string | undefined,
  page?: string,
): void {
  const { pages = {}, ...shared } = readChoices(personId, life);
  const group: Record<string, string | undefined> = page ? { ...pages[page] } : shared;
  group[key] = value || undefined;
  const next = page ? { ...shared, pages: { ...pages, [page]: group } } : { ...group, pages };
  writeJson(storeOf(life), storageKey(personId), next);
}

export function rememberPageChoice(
  personId: string | null,
  path: string,
  key: string,
  value: string | undefined,
): void {
  rememberChoice(personId, key, value, choicePage(key, path));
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
  known: KnownChoices = {},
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
    (visible === undefined || visible.has(stored.team))
  ) {
    next.scope = stored.team;
  }

  const shownTeam = teamPersonOnPath(pathname) ?? next.scope ?? personId ?? "";
  if (
    stored.direct &&
    (allowed.has("scope") || pageKey(pathname) === "my-team") &&
    stored.direct === normalizePersonId(String(shownTeam))
  ) {
    next.direct = true;
  }

  const page: Record<string, string | undefined> = {};
  for (const key of allowed) page[key] = stored.pages?.[choicePage(key, pathname)]?.[key];
  const parsed = validatePortalSearch({ ...page, tag: storedTag(page.tag) });
  for (const key of allowed) {
    const value = parsed[key as keyof typeof parsed];
    if (value === undefined || value === "") continue;
    const kept = typeof value === "string" ? stillKnown(key, value, known) : value;
    if (kept !== undefined) next[key] = kept;
  }

  const visit = readVisitSearch(personId, pathname);
  if (visit && allowed.has("q")) next.q = visit;
  if (visit && allowed.has("find")) next.find = visit;

  return next;
}

function stillKnown(key: string, value: string, known: KnownChoices): string | undefined {
  switch (key) {
    case "role":
      return knownEntries(value, known.roles, 1);
    case "metrics":
      return knownEntries(value, known.metrics, 1);
    case "members": {
      const without = value.startsWith("-") ? "-" : "";
      const kept = knownEntries(value.slice(without.length), known.people, 1);
      return kept && `${without}${kept}`;
    }
    case "compare":
      return knownEntries(value, known.people, 2);
    default:
      return value;
  }
}

function knownEntries(
  value: string,
  known: ReadonlySet<string> | undefined,
  least: number,
): string | undefined {
  if (!known || value === "none") return value;
  const kept = value.split(",").filter((entry) => known.has(entry));
  return kept.length >= least ? kept.join(",") : undefined;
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
  if (visible === undefined) return team;
  return visible.has(team) ? team : undefined;
}

export function peopleTeamOf(
  pathname: string,
  personId: string | null,
  visible: ReadonlySet<string> | undefined,
  own: string,
): string {
  return teamPersonOnPath(pathname) ?? storedPeopleTeam(personId, visible) ?? own;
}
