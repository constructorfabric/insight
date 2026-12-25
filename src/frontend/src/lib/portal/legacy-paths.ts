import { isPersonId, normalizePersonId } from "@/lib/metrics/entity";
import { filledPath } from "@/lib/portal/portal-routes";

export interface LegacyViewer {
  personId: string;
  hasReports: boolean;
}

export interface LegacyTarget {
  pathname: string;
  search: Record<string, unknown>;
  replace: true;
}

const WORK_PROFILE_LIST = /^\/people\/([^/]+)\/team\/score\/?$/;

export function legacyRedirect(
  path: string,
  search: Record<string, unknown>,
  viewer: LegacyViewer,
): LegacyTarget | null {
  const match = WORK_PROFILE_LIST.exec(path);
  if (!match) return null;

  const kept = keptSearch(search);
  const focus = personKey(search.focus);
  if (focus) {
    return {
      pathname: filledPath({ zone: "people", person: focus, item: "scoring" }),
      search: kept,
      replace: true,
    };
  }

  const owner = normalizePersonId(match[1] ?? "");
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

function keptSearch(search: Record<string, unknown>): Record<string, unknown> {
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(search)) {
    if (key === "scope" || key === "focus" || key === "direct") continue;
    if (value === undefined) continue;
    next[key] = value;
  }
  return next;
}

function personKey(value: unknown): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  const id = normalizePersonId(value);
  return isPersonId(id) ? id : undefined;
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
