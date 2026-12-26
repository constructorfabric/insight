import { redirect } from "@tanstack/react-router";

import { teamLegacyHref } from "@/lib/portal/legacy-paths";
import { legacyViewer } from "@/lib/portal/legacy-viewer";

export function isLegacyTeamRedirectUrl(
  pathname: string,
  search: Record<string, unknown>,
): boolean {
  const path = pathname.length > 1 && pathname.endsWith("/") ? pathname.slice(0, -1) : pathname;
  if (/\/team\/score$/.test(path)) return true;
  return typeof search.team === "string" && search.team !== "";
}

export async function redirectLegacyTeam(
  pathname: string,
  search: Record<string, unknown>,
): Promise<void> {
  let viewer;
  try {
    viewer = await legacyViewer();
  } catch (cause) {
    if (isLegacyTeamRedirectUrl(pathname, search)) throw cause;
    return;
  }
  const href = teamLegacyHref(pathname, search, viewer);
  if (href) throw redirect({ href, replace: true });
}
