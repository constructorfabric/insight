import { reservedDashboardName } from "@/lib/custom/dashboard-path";
import { normalizePersonId } from "@/lib/metrics/entity";
import { parseScope, type Scope } from "@/lib/portal/identity-scopes";
import {
  validatePortalSearch,
  type PortalSearch,
} from "@/lib/portal/portal-search";

const RANGE_KEYS = ["period", "from", "to"] as const;
const PERIOD_KEYS = ["slice", ...RANGE_KEYS] as const;
const SCOPE_KEYS = ["scope", "direct"] as const;
const IDENTITY_KEYS = ["src", "find"] as const;

function trimPath(pathname: string): string {
  return pathname.length > 1 && pathname.endsWith("/") ? pathname.slice(0, -1) : pathname;
}

function isTeamPage(path: string): boolean {
  return /^\/people\/(?:team|[^/]+\/team)(?:\/(?:roster|metrics|over-time))?$/.test(path);
}

function isPersonPage(path: string): boolean {
  return /^\/people\/(?!work-profiles$)(?!team(?:\/|$))[^/]+(?:\/(?!team(?:\/|$)|work-profile$)[^/]+)?$/.test(
    path,
  );
}

function isWorkProfilePage(path: string): boolean {
  return path === "/people/work-profiles" || /^\/people\/[^/]+\/work-profile$/.test(path);
}

export function teamPersonOnPath(pathname: string): string | undefined {
  const match = /^\/people\/([^/]+)\/team(?:\/(?:roster|metrics|over-time))?$/.exec(trimPath(pathname));
  return match?.[1];
}

function isDashboardPage(path: string): boolean {
  const match = /^\/dashboards\/([^/]+)$/.exec(path);
  return match != null && !reservedDashboardName(match[1] ?? "");
}

function identityScopeOnPath(path: string): Scope | undefined {
  const match = /^\/manage\/identities(?:\/([^/]+))?$/.exec(path);
  return match ? parseScope(match[1]) : undefined;
}

export function keysReadByPath(pathname: string): string[] {
  const path = trimPath(pathname);
  const keys = new Set<string>();

  if (
    path === "/home" ||
    path.startsWith("/home/") ||
    path === "/explore" ||
    path.startsWith("/explore/") ||
    path === "/reports" ||
    path.startsWith("/reports/") ||
    isPersonPage(path) ||
    isTeamPage(path)
  ) {
    for (const key of PERIOD_KEYS) keys.add(key);
  }

  if (
    path === "/explore" ||
    path.startsWith("/explore/") ||
    path === "/reports" ||
    path.startsWith("/reports/")
  ) {
    for (const key of SCOPE_KEYS) keys.add(key);
  }

  if (isTeamPage(path) && !/\/(?:metrics|over-time)$/.test(path)) keys.add("direct");

  if (isWorkProfilePage(path)) keys.add("role");
  if (path === "/people/work-profiles") keys.add("sort");

  if (/\/team\/(?:metrics|over-time)$/.test(path)) keys.add("metrics");

  if (/\/team\/metrics$/.test(path)) {
    keys.add("compare");
    keys.add("sort");
  }

  if (/\/team\/over-time$/.test(path)) {
    keys.add("weeks");
    keys.add("change");
  }

  if (path.startsWith("/explore/ai")) keys.add("sort");

  if (/\/team\/roster$/.test(path)) keys.add("q");
  if (/\/people\/(?:team|[^/]+\/team)$/.test(path)) {
    keys.add("members");
    keys.add("sort");
  }

  if (path === "/manage/identities" || path.startsWith("/manage/identities/")) {
    for (const key of IDENTITY_KEYS) keys.add(key);
  }
  if (path === "/manage/identities" || path.startsWith("/manage/identities/review")) {
    keys.add("kind");
  }

  if (path === "/manage/usage") {
    for (const key of RANGE_KEYS) keys.add(key);
    keys.add("q");
    keys.add("sort");
    keys.add("actions");
    keys.add("pages");
    keys.add("feedback");
  }

  if (path === "/dashboards" || path.startsWith("/dashboards/folders/")) {
    keys.add("tag");
    keys.add("q");
  }

  if (
    path === "/dashboards/metrics" ||
    path === "/dashboards/widgets" ||
    path === "/dashboards/datasets" ||
    path === "/dashboards/alerts"
  ) {
    keys.add("q");
  }

  if (path.startsWith("/dashboards/datasets/")) keys.add("sort");

  if (isDashboardPage(path)) keys.add("range");

  if (path.startsWith("/dashboards/metrics/") || path.startsWith("/dashboards/widgets/")) {
    keys.add("range");
    keys.add("sort");
  }

  if (path === "/reports" || path.startsWith("/reports/")) {
    keys.add("metrics");
    keys.add("subject");
    keys.add("grain");
  }

  if (/^\/explore\/[^/]+\/[^/]+$/.test(path) && !path.startsWith("/explore/ai")) {
    keys.add("repo");
  }
  const identityScope = identityScopeOnPath(path);
  if (identityScope) keys.add("acct");
  if (identityScope === "find") keys.add("person");
  if (path === "/dashboards") {
    keys.add("owned");
    keys.add("folder");
  }
  if (/^\/people\/[^/]+\/team\/score$/.test(path)) {
    keys.add("focus");
    keys.add("role");
  }
  if (/^\/people\/[^/]+\/team\/metrics$/.test(path)) keys.add("team");

  return [...keys];
}

export function searchKeptOnPath(
  pathname: string,
  raw: Record<string, unknown>,
  viewerId: string | null,
): Record<string, unknown> {
  const parsed = validatePortalSearch(raw);
  const allowed = new Set(keysReadByPath(pathname));
  const path = trimPath(pathname);
  if (/^\/people\/[^/]+\/team\/metrics$/.test(path) && parsed.team) {
    allowed.add("weeks");
    allowed.add("change");
    allowed.add("metrics");
  }
  const next: Record<string, unknown> = {};
  const reader = viewerId ? normalizePersonId(viewerId) : "";

  for (const key of allowed) {
    const value = parsed[key as keyof PortalSearch];
    if (value === undefined) continue;
    if (
      key === "scope" &&
      reader !== "" &&
      typeof value === "string" &&
      normalizePersonId(value) === reader
    ) {
      continue;
    }
    next[key] = value;
  }

  return next;
}

export function searchOverStored(
  stored: Record<string, unknown>,
  link: Record<string, unknown>,
): Record<string, unknown> {
  const own = definedSearch(link);
  const next = { ...stored };
  for (const choice of [RANGE_KEYS, SCOPE_KEYS]) {
    if (choice.some((key) => own[key] !== undefined)) for (const key of choice) delete next[key];
  }
  return { ...next, ...own };
}

export function searchForOtherTeam(search: object): Record<string, unknown> {
  return { ...search, members: undefined, compare: undefined, direct: undefined };
}

export function searchForOtherTable<Search extends object>(search: Search): Search {
  return { ...search, sort: undefined };
}

export function definedSearch(raw: Record<string, unknown>): Record<string, unknown> {
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (value === undefined || value === false || value === "") continue;
    next[key] = value;
  }
  return next;
}

export function sameSearch(
  left: Record<string, unknown>,
  right: Record<string, unknown>,
): boolean {
  const a = definedSearch(left);
  const b = definedSearch(right);
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  for (const key of keys) {
    if (!sameSearchValue(a[key], b[key])) return false;
  }
  return true;
}

function sameSearchValue(left: unknown, right: unknown): boolean {
  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) {
      return false;
    }
    return left.every((item, index) => String(item) === String(right[index]));
  }
  if (left === undefined || right === undefined) return left === right;
  return String(left) === String(right);
}
