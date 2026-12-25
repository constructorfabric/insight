import { isPersonId, normalizePersonId } from "@/lib/metrics/entity";
import { encodePathValue } from "@/lib/portal/path-value";
import { searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { filledPath, teamItem } from "@/lib/portal/portal-routes";

export interface LegacyViewer {
  personId: string;
  hasReports: boolean;
  isFlat?: boolean;
}

export interface LegacyTarget {
  pathname: string;
  search: Record<string, unknown>;
  replace: true;
}

const WORK_PROFILE_LIST = /^\/people\/([^/]+)\/team\/score\/?$/;
const TEAM_PAGE = /^\/people\/([^/]+)\/team(?:\/([^/]+))?\/?$/;

export function legacyRedirect(
  path: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): LegacyTarget | null {
  const score = WORK_PROFILE_LIST.exec(path);
  if (score) return workProfileRedirect(score[1] ?? "", search, viewer);

  const named = namedThingRedirect(path, search, viewer);
  if (named) return named;

  const team = TEAM_PAGE.exec(path);
  if (!team) return null;

  const owner = normalizePersonId(team[1] ?? "");
  if (!isPersonId(owner)) return null;

  const view = team[2];
  const overTime = personKey(search.team);
  if (view === "metrics" && overTime) {
    const pathname = filledPath({
      zone: "people",
      person: viewer.isFlat ? undefined : overTime,
      item: "over-time",
    });
    return {
      pathname,
      search: searchKeptOnPath(pathname, keptSearch(search, ["team"]), viewer.personId),
      replace: true,
    };
  }

  if (!viewer.isFlat) return null;

  const item = view ? teamItem(view) : "roster";
  if (view && !item) return null;
  const pathname = filledPath({ zone: "people", item: item ?? "roster" });
  return {
    pathname,
    search: searchKeptOnPath(pathname, keptSearch(search), viewer.personId),
    replace: true,
  };
}

function namedThingRedirect(
  path: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): LegacyTarget | null {
  const repo = textKey(search.repo);
  const repoPage = /^\/explore\/([^/]+)\/([^/]+)\/?$/.exec(path);
  if (repo && repoPage) {
    const pathname = `/explore/${repoPage[1]}/${repoPage[2]}/${encodePathValue(repo)}`;
    return {
      pathname,
      search: searchKeptOnPath(pathname, keptSearch(search, ["repo"]), viewer.personId),
      replace: true,
    };
  }

  const acct = textKey(search.acct);
  const person = personKey(search.person);
  if (path === "/manage/identities/find" || path === "/manage/identities/find/") {
    if (person) {
      const pathname = `/manage/identities/people/${person}`;
      return {
        pathname,
        search: searchKeptOnPath(pathname, keptSearch(search, ["acct", "person"]), viewer.personId),
        replace: true,
      };
    }
    if (acct) {
      const pathname = `/manage/identities/accounts/${encodePathValue(acct)}`;
      return {
        pathname,
        search: searchKeptOnPath(pathname, keptSearch(search, ["acct", "person"]), viewer.personId),
        replace: true,
      };
    }
  }
  if ((path === "/manage/identities" || path === "/manage/identities/") && acct) {
    const pathname = `/manage/identities/review/${encodePathValue(acct)}`;
    return {
      pathname,
      search: searchKeptOnPath(pathname, keptSearch(search, ["acct", "person"]), viewer.personId),
      replace: true,
    };
  }

  const folder = textKey(search.folder);
  if ((path === "/dashboards" || path === "/dashboards/") && folder) {
    const pathname = `/dashboards/folders/${encodePathValue(folder)}`;
    return {
      pathname,
      search: searchKeptOnPath(pathname, keptSearch(search, ["folder"]), viewer.personId),
      replace: true,
    };
  }

  return null;
}

function textKey(value: unknown): string | undefined {
  return typeof value === "string" && value !== "" ? value : undefined;
}

function workProfileRedirect(
  ownerRaw: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): LegacyTarget {
  const kept = keptSearch(search);
  const focus = personKey(search.focus);
  if (focus) {
    const pathname = filledPath({ zone: "people", person: focus, item: "scoring" });
    return {
      pathname,
      search: searchKeptOnPath(pathname, kept, viewer.personId),
      replace: true,
    };
  }

  const owner = normalizePersonId(ownerRaw);
  const reader = normalizePersonId(viewer.personId);
  if (!viewer.hasReports && owner === reader) {
    const pathname = filledPath({ zone: "people", person: reader, item: "scoring" });
    return {
      pathname,
      search: searchKeptOnPath(pathname, kept, viewer.personId),
      replace: true,
    };
  }

  const pathname = filledPath({ zone: "people", item: "scoring" });
  return {
    pathname,
    search: searchKeptOnPath(pathname, kept, viewer.personId),
    replace: true,
  };
}

function keptSearch(
  search: Record<string, unknown>,
  extra: readonly string[] = [],
): Record<string, unknown> {
  const drop = new Set(["scope", "focus", "direct", ...extra]);
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(search)) {
    if (drop.has(key) || value === undefined) continue;
    next[key] = value;
  }
  return next;
}

function personKey(value: unknown): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  const id = normalizePersonId(value);
  return isPersonId(id) ? id : undefined;
}

export function teamLegacyHref(
  pathname: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): string | null {
  const next = legacyRedirect(pathname, search, viewer);
  return next ? hrefOf(next.pathname, next.search) : null;
}

export function hrefOf(pathname: string, search: Record<string, unknown>): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(search)) {
    if (value === undefined || value === false || value === "") continue;
    if (Array.isArray(value)) {
      for (const item of value) params.append(key, String(item));
      continue;
    }
    params.set(key, String(value));
  }
  const query = params.toString();
  return query ? `${pathname}?${query}` : pathname;
}
