import { redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";
import {
  hrefOf,
  legacyTeamTarget,
  legacyThingTarget,
  type LegacyTarget,
} from "@/lib/portal/legacy-paths";
import { legacyViewer } from "@/lib/portal/legacy-viewer";

interface OldLink {
  pathname: string;
  search: object;
}

export function redirectLegacyThing({ pathname, search }: OldLink): void {
  follow(legacyThingTarget(pathname, { ...search }, getViewerPersonId() ?? ""));
}

export async function redirectLegacyTeam({ pathname, search }: OldLink): Promise<void> {
  const query: Record<string, unknown> = { ...search };
  if (!/\/team\/score\/?$/.test(pathname) && !query.team) return;
  follow(legacyTeamTarget(pathname, query, await legacyViewer()));
}

function follow(target: LegacyTarget | null): void {
  if (target) throw redirect({ href: hrefOf(target.pathname, target.search), replace: true });
}
