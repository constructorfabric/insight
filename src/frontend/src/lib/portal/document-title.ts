import { screenLabel } from "@/lib/portal/screen-label";

export const DOCUMENT_TITLE_APP = "Insight";

const CRUMB = " › ";
const DOT = " · ";
const HOME_DEFAULT_VIEW_PATH = "/home";
const HOME_SCREEN_PATH = "/";

export function appTitle(tenantDisplayName?: string | null): string {
  return tenantDisplayName?.trim() || DOCUMENT_TITLE_APP;
}

export function documentTitle(
  screenPath: string,
  subject?: string | null,
  app: string = DOCUMENT_TITLE_APP
): string {
  const named = screenLabel(screenPath);
  if (named.startsWith("/")) {
    return finish(subject?.trim() ? [subject.trim()] : [], app);
  }

  const echoed = pathSegments(screenPath);
  const parts: string[] = [];
  const specific = subject?.trim();
  if (specific) parts.push(specific);
  const crumbs = named.split(CRUMB);
  for (let i = crumbs.length - 1; i >= 0; i -= 1) {
    const crumb = crumbs[i]?.trim();
    if (crumb && !echoed.has(crumb)) parts.push(crumb);
  }
  return finish(parts, app);
}

export function titleScreenPath(pathname: string): string {
  const path = strip(pathname);
  return path === HOME_DEFAULT_VIEW_PATH ? HOME_SCREEN_PATH : path;
}

export function dashboardSubject(
  title: string | null | undefined,
  name: string | null | undefined
): string | null {
  return title?.trim() || name?.trim() || null;
}

function finish(parts: readonly string[], app: string): string {
  if (parts.length === 0) return app;
  return `${parts.join(DOT)}${DOT}${app}`;
}

function strip(pathname: string): string {
  if (pathname.length > 1 && pathname.endsWith("/")) {
    return pathname.replace(/\/+$/, "");
  }
  return pathname;
}

function pathSegments(screenPath: string): Set<string> {
  const segments = new Set<string>();
  for (const segment of strip(screenPath).split("/")) {
    if (!segment) continue;
    try {
      segments.add(decodeURIComponent(segment));
    } catch {
      segments.add(segment);
    }
  }
  return segments;
}

