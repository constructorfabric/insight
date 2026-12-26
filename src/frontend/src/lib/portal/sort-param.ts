export interface SortParam {
  key: string;
  descending: boolean;
}

export function parseSortParam(raw: string | undefined): SortParam | null {
  if (!raw) return null;
  const descending = raw.startsWith("-");
  const key = descending ? raw.slice(1) : raw;
  return key ? { key, descending } : null;
}

export function formatSortParam({ key, descending }: SortParam): string {
  return descending ? `-${key}` : key;
}
