const MOCK_PAGE_SIZE = 8;

export function pageOf<T>(items: T[], params: URLSearchParams, query: string) {
  const limit = Math.min(Number(params.get("limit") ?? 20), MOCK_PAGE_SIZE);
  const cursor = params.get("cursor");
  const decoded = cursor ? JSON.parse(atob(cursor)) : null;
  const offset = decoded?.q === query ? Number(decoded.at) : 0;

  const slice = items.slice(offset, offset + limit);
  const next = offset + slice.length;
  const more = next < items.length;

  return {
    items: slice,
    next_cursor: more ? btoa(JSON.stringify({ q: query, at: next })) : null,
  };
}
