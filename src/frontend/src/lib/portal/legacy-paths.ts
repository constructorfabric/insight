import { isPersonId, normalizePersonId } from "@/lib/metrics/entity";
import { encodePathValue } from "@/lib/portal/path-value";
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

  const named = namedThingRedirect(path, search);
  if (named) return named;

  const team = TEAM_PAGE.exec(path);
  if (!team) return null;

  const owner = normalizePersonId(team[1] ?? "");
  if (!isPersonId(owner)) return null;

  const view = team[2];
  const overTime = personKey(search.team);
  if (view === "metrics" && overTime) {
    return {
      pathname: filledPath({
        zone: "people",
        person: viewer.isFlat ? undefined : overTime,
        item: "over-time",
      }),
      search: keptSearch(search, ["team"]),
      replace: true,
    };
  }

  if (!viewer.isFlat) return null;

  const item = view ? teamItem(view) : "roster";
  if (view && !item) return null;
  return {
    pathname: filledPath({ zone: "people", item: item ?? "roster" }),
    search: keptSearch(search),
    replace: true,
  };
}

function namedThingRedirect(
  path: string,
  search: Record<string, unknown>,
): LegacyTarget | null {
  const repo = textKey(search.repo);
  const repoPage = /^\/explore\/([^/]+)\/([^/]+)\/?$/.exec(path);
  if (repo && repoPage) {
    return {
      pathname: `/explore/${repoPage[1]}/${repoPage[2]}/${encodePathValue(repo)}`,
      search: keptSearch(search, ["repo"]),
      replace: true,
    };
  }

  const acct = textKey(search.acct);
  const person = personKey(search.person);
  if (path === "/manage/identities/find" || path === "/manage/identities/find/") {
    if (person) {
      return {
        pathname: `/manage/identities/people/${person}`,
        search: keptSearch(search, ["acct", "person"]),
        replace: true,
      };
    }
    if (acct) {
      return {
        pathname: `/manage/identities/accounts/${encodePathValue(acct)}`,
        search: keptSearch(search, ["acct", "person"]),
        replace: true,
      };
    }
  }
  if ((path === "/manage/identities" || path === "/manage/identities/") && acct) {
    return {
      pathname: `/manage/identities/review/${encodePathValue(acct)}`,
      search: keptSearch(search, ["acct", "person"]),
      replace: true,
    };
  }

  const folder = textKey(search.folder);
  if ((path === "/dashboards" || path === "/dashboards/") && folder) {
    return {
      pathname: `/dashboards/folders/${encodePathValue(folder)}`,
      search: keptSearch(search, ["folder"]),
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
    return {
      pathname: filledPath({ zone: "people", person: focus, item: "scoring" }),
      search: kept,
      replace: true,
    };
  }

  const owner = normalizePersonId(ownerRaw);
  const reader = normalizePersonId(viewer.personId);
  if (!viewer.hasReports && owner === reader) {
    return {
      pathname: filledPath({ zone: "people", person: reader, item: "scoring" }),
      search: kept,
      replace: true,
    };
  }

  return {
    pathname: filledPath({ zone: "people", item: "scoring" }),
    search: kept,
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
    params.set(key, String(value));
  }
  const query = params.toString();
  return query ? `${pathname}?${query}` : pathname;
}
