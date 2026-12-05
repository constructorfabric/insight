// SAFETY: a column may be named `constructor` or `toString`, so a lookup by column reads own keys only.
export const own = <T>(record: Partial<Record<string, T>>, key: string) =>
  Object.hasOwn(record, key) ? record[key] : undefined;

export const BUCKET = "bucket";

// INVARIANT: the bucket title names no grain. FrontX reads a title only when it loads the board, so a title that changes with the range reloads every cell.
const BUCKET_TITLE = "Date";

const readable = (column: string) => {
  const spaced = column.replace(/_+/g, " ").trim();
  return spaced ? spaced[0].toUpperCase() + spaced.slice(1) : column;
};

export function columnName(
  column: string,
  labels: Partial<Record<string, string>> = {}
): string {
  const label = own(labels, column);
  if (label) return label;
  if (column === BUCKET) return BUCKET_TITLE;
  return readable(column);
}
