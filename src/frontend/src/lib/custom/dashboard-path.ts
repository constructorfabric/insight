const RESERVED = new Set(["folders", "metrics", "widgets", "datasets", "alerts", "new", "edit"]);

export function dashboardIdFromPath(pathname: string): string {
  const match = pathname.match(/^\/dashboards\/([^/]+)/);
  if (!match) return "";
  const id = decodeURIComponent(match[1] ?? "");
  return RESERVED.has(id) ? "" : id;
}
