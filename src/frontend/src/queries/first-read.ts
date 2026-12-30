import type { UseQueryResult } from "@tanstack/react-query";

export function firstRead({
  data,
  isPending,
  errorUpdateCount,
}: Pick<UseQueryResult, "data" | "isPending" | "errorUpdateCount">): {
  isPending: boolean;
  isError: boolean;
} {
  const isError = data === undefined && errorUpdateCount > 0;
  return { isPending: isPending && !isError, isError };
}
