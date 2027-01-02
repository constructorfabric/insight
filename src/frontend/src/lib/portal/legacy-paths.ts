import { defaultStringifySearch } from "@tanstack/react-router";

import { isPersonId, normalizePersonId } from "@/lib/metrics/entity";
import { definedSearch, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { directionLens, filledPath, type NavTarget } from "@/lib/portal/portal-routes";

export interface LegacyViewer {
  personId: string;
  hasReports: boolean;
  isFlat?: boolean;
}

export interface LegacyTarget {
  pathname: string;
  search: Record<string, unknown>;
}

const WORK_PROFILE_LIST = /^\/people\/([^/]+)\/team\/score\/?$/;
const TEAM_METRICS = /^\/people\/([^/]+)\/team\/metrics\/?$/;
const SCOPED_TEAM_PAGE = /^\/people\/([^/]+)\/team(?:\/(metrics))?\/?$/;
const LENS_PAGE = /^\/explore\/([^/]+)\/([^/]+)\/?$/;

export function legacyTeamTarget(
  path: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): LegacyTarget | null {
  const list = WORK_PROFILE_LIST.exec(path);
  if (list) {
    const reader = normalizePersonId(viewer.personId);
    const ownList = !viewer.hasReports && normalizePersonId(list[1] ?? "") === reader;
    const person = personKey(search.focus) ?? (ownList ? reader : undefined);
    return targetOf({ zone: "people", person, item: "scoring" }, search, viewer.personId);
  }

  const team = TEAM_METRICS.exec(path) ? personKey(search.team) : undefined;
  if (!team) return null;
  const person = viewer.isFlat ? undefined : team;
  return targetOf({ zone: "people", person, item: "over-time" }, search, viewer.personId);
}

export function legacyScopeTarget(
  path: string,
  search: Record<string, unknown>,
  viewerId: string | null,
): LegacyTarget | null {
  const [, lead, item] = SCOPED_TEAM_PAGE.exec(path) ?? [];
  const scope = personKey(search.scope);
  if (!lead || !scope || scope === normalizePersonId(lead)) return null;
  if (item === "metrics" && personKey(search.team)) return null;

  return targetOf({ zone: "people", person: scope, item }, search, viewerId);
}

export function legacyThingTarget(
  path: string,
  search: Record<string, unknown>,
  viewerId: string,
): LegacyTarget | null {
  const thing = thingInQuery(path.length > 1 ? path.replace(/\/$/, "") : path, search);
  return thing && targetOf(thing, search, viewerId);
}

function thingInQuery(path: string, search: Record<string, unknown>): NavTarget | null {
  const repo = textKey(search.repo);
  const [, dir, slug] = LENS_PAGE.exec(path) ?? [];
  const lens = dir && slug ? directionLens(dir, slug)?.lens : undefined;
  if (repo && lens) return { zone: "directions", dir, lens, repo };

  const account = textKey(search.acct);
  if (path === "/manage/identities/find") {
    const person = personKey(search.person);
    if (person) return { zone: "manage", item: "identities", person };
    if (account) return { zone: "manage", item: "identities", account };
  }
  if (path === "/manage/identities" && account) {
    return { zone: "manage", item: "identities", review: account };
  }

  const folder = textKey(search.folder);
  if (path === "/dashboards" && folder) return { zone: "custom", folder };

  return null;
}

function targetOf(
  target: NavTarget,
  search: Record<string, unknown>,
  viewerId: string | null,
): LegacyTarget {
  const pathname = filledPath(target);
  return { pathname, search: searchKeptOnPath(pathname, search, viewerId) };
}

function textKey(value: unknown): string | undefined {
  return typeof value === "string" && value !== "" ? value : undefined;
}

function personKey(value: unknown): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  const id = normalizePersonId(value);
  return isPersonId(id) ? id : undefined;
}

export function hrefOf(pathname: string, search: Record<string, unknown>): string {
  return `${pathname}${defaultStringifySearch(definedSearch(search))}`;
}
