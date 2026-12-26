import { useNavigate, useSearch } from "@tanstack/react-router";
import { useCallback } from "react";

import type { OwnedFilter } from "@/api/custom-client";
import { parseISOCalendarDate, validateDateRange } from "@/api/period-to-date-range";
import { isRangeToken } from "@/lib/custom/time-range";
import { parseReviewKind, type ReviewKind } from "@/lib/identities/review-kinds";
import { formatSources, parseSources } from "@/lib/identities/sources";
import { asTeamTimeWeeks, type TeamTimeWeeks } from "@/lib/portal/metrics-team-time";
import type { PeriodValue } from "@/types/insight";

export interface GlobalSearch {
  scope?: string;
  direct?: boolean;
  slice?: string;
  period?: PeriodValue;
  from?: string;
  to?: string;
}

export interface ExploreSearch {
  repo?: string;
}

export interface IdentitiesSearch {
  acct?: string;
  src?: string;
  person?: string;
  find?: string;
  kind?: Exclude<ReviewKind, "all">;
}

export interface MetricsViewSearch {
  metrics?: string;
  compare?: string;
  focus?: string;
  role?: string;
  team?: string;
  change?: string;
  weeks?: TeamTimeWeeks;
}

export interface DashboardListSearch {
  folder?: string;
  tag?: string[];
  owned?: OwnedFilter;
}

export interface DashboardSearch {
  range?: string;
}

export interface PageChoiceSearch {
  q?: string;
  sort?: string;
  actions?: string;
  pages?: string;
  feedback?: string;
  members?: string;
  subject?: "people" | "tenant";
  grain?: "day" | "week" | "month" | "quarter" | "year";
}

export type PortalSearch = GlobalSearch &
  ExploreSearch &
  IdentitiesSearch &
  MetricsViewSearch &
  DashboardListSearch &
  DashboardSearch &
  PageChoiceSearch;

const PERIODS = new Set<string>(["week", "month", "quarter", "year"]);
const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
const METRIC_KEY = /^(none|[a-z][a-z0-9_]*\.[a-z0-9_.]+|personal\.[A-Za-z0-9_-]{1,128})$/;
const PERSON_ID = /^[0-9a-z-]+$/;
const ROLE_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

const IDENTITY_MAX_SOURCES = 20;
const IDENTITY_MAX_SOURCE_CHARS = 30;

function str(v: unknown): string | undefined {
  return typeof v === "string" && v !== "" ? v : undefined;
}

function scalar(v: unknown): string | undefined {
  return typeof v === "number" || typeof v === "boolean" ? String(v) : str(v);
}

function list(v: unknown, part: RegExp): string | undefined {
  const parts = (str(v) ?? "").split(",").filter((value) => part.test(value));
  return parts.length > 0 ? parts.join(",") : undefined;
}

function strs(v: unknown): string[] | undefined {
  const values = (Array.isArray(v) ? v : [v])
    .map(scalar)
    .filter((value) => value !== undefined);

  return values.length > 0 ? values : undefined;
}

// WORKAROUND: the router spreads a validator's result over the raw query, so every validator
// returns each of its keys, `undefined` when dropped.

export function validateGlobalSearch(raw: Record<string, unknown>): GlobalSearch {
  const period = str(raw.period);
  const from = str(raw.from);
  const to = str(raw.to);
  const custom =
    from && to && ISO_DATE.test(from) && ISO_DATE.test(to) && validateDateRange({ from, to }).valid;
  return {
    scope: str(raw.scope)?.toLowerCase(),
    direct: raw.direct === true || raw.direct === "true" || raw.direct === 1 ? true : undefined,
    slice: str(raw.slice),
    period: period && PERIODS.has(period) ? (period as PeriodValue) : undefined,
    from: custom ? from : undefined,
    to: custom ? to : undefined,
  };
}

export function validateExploreSearch(raw: Record<string, unknown>): ExploreSearch {
  return { repo: str(raw.repo) };
}

export function validateIdentitiesSearch(raw: Record<string, unknown>): IdentitiesSearch {
  return {
    acct: str(raw.acct),
    src: formatSources(
      parseSources(str(raw.src))
        .filter((source) => source.length <= IDENTITY_MAX_SOURCE_CHARS)
        .slice(0, IDENTITY_MAX_SOURCES),
    ),
    person: str(raw.person)?.toLowerCase(),
    find: str(raw.find),
    kind: reviewKindParam(str(raw.kind)),
  };
}

function reviewKindParam(value: string | undefined): IdentitiesSearch["kind"] {
  const kind = parseReviewKind(value);
  return kind === "all" ? undefined : kind;
}

export function validateMetricsViewSearch(raw: Record<string, unknown>): MetricsViewSearch {
  const focus = str(raw.focus)?.toLowerCase();
  const role = str(raw.role)?.toLowerCase();
  const team = str(raw.team)?.toLowerCase();
  const change = str(raw.change);
  return {
    metrics: list(raw.metrics, METRIC_KEY),
    compare: list(str(raw.compare)?.toLowerCase(), PERSON_ID),
    focus: focus && PERSON_ID.test(focus) ? focus : undefined,
    role: role && ROLE_ID.test(role) ? role : undefined,
    team: team && PERSON_ID.test(team) ? team : undefined,
    change: change && parseISOCalendarDate(change) ? change : undefined,
    weeks: asTeamTimeWeeks(raw.weeks),
  };
}

export function validateDashboardListSearch(raw: Record<string, unknown>): DashboardListSearch {
  return {
    folder: str(raw.folder),
    tag: strs(raw.tag),
    owned: raw.owned === "me" || raw.owned === "shared" ? raw.owned : undefined,
  };
}

const SORT_KEY = /^-?[A-Za-z][A-Za-z0-9_.:-]{0,127}$/;
const TABLE_CHOICE_KEY = /^(?:sort|q)\.[A-Za-z0-9_.:~-]{1,128}$/;

export function isDashboardTableKey(key: string): boolean {
  return TABLE_CHOICE_KEY.test(key);
}

export function dashboardTableSearch(
  raw: Record<string, unknown>,
): Record<string, string> {
  const next: Record<string, string> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (!isDashboardTableKey(key)) continue;
    const text = str(value);
    if (!text) continue;
    if (key.startsWith("sort.") && !SORT_KEY.test(text)) continue;
    next[key] = text;
  }
  return next;
}

export function validateDashboardSearch(raw: Record<string, unknown>): DashboardSearch {
  return {
    range: isRangeToken(str(raw.range) ?? "") ? str(raw.range) : undefined,
    ...dashboardTableSearch(raw),
  } as DashboardSearch;
}

const GRAINS = new Set(["day", "week", "month", "quarter", "year"]);

function sortParam(raw: unknown): string | undefined {
  const sort = str(raw);
  return sort && SORT_KEY.test(sort) ? sort : undefined;
}

export function validatePageChoiceSearch(raw: Record<string, unknown>): PageChoiceSearch {
  const subject = str(raw.subject);
  const grain = str(raw.grain);
  return {
    q: str(raw.q),
    sort: sortParam(raw.sort),
    actions: sortParam(raw.actions),
    pages: sortParam(raw.pages),
    feedback: sortParam(raw.feedback),
    members:
      str(raw.members) === "none" ? "none" : list(str(raw.members)?.toLowerCase(), PERSON_ID),
    subject: subject === "people" || subject === "tenant" ? subject : undefined,
    grain: grain && GRAINS.has(grain) ? (grain as PageChoiceSearch["grain"]) : undefined,
  };
}

export function validatePortalSearch(raw: Record<string, unknown>): PortalSearch {
  return {
    ...validateGlobalSearch(raw),
    ...validateExploreSearch(raw),
    ...validateIdentitiesSearch(raw),
    ...validateMetricsViewSearch(raw),
    ...validateDashboardListSearch(raw),
    ...validateDashboardSearch(raw),
    ...validatePageChoiceSearch(raw),
    ...dashboardTableSearch(raw),
  };
}

export function usePortalSearch(): PortalSearch {
  return useSearch({ strict: false }) as PortalSearch;
}

export type PortalSearchPatch =
  | Partial<PortalSearch>
  | Record<string, unknown>
  | ((prev: PortalSearch) => Partial<PortalSearch> | Record<string, unknown>);

export function applySearchPatch(
  prev: Record<string, unknown>,
  patch: Partial<PortalSearch> | Record<string, unknown>,
): Record<string, unknown> {
  const next = { ...prev };
  for (const [key, value] of Object.entries(patch)) {
    if (value === "" || value === false || value === undefined) delete next[key];
    else next[key] = value;
  }
  return next;
}

export function useSetPortalSearch(): (
  patch: PortalSearchPatch,
  opts?: { replace?: boolean },
) => void {
  const navigate = useNavigate();
  return useCallback(
    (patch, opts) => {
      void navigate({
        to: ".",
        search: (prev: Record<string, unknown>) => {
          const resolved = typeof patch === "function" ? patch(prev as PortalSearch) : patch;
          return applySearchPatch(prev, resolved);
        },
        replace: opts?.replace ?? false,
        resetScroll: false,
      });
    },
    [navigate],
  );
}
