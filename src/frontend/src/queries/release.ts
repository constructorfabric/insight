import {
  queryOptions,
  useQuery,
  type UseQueryResult,
} from "@tanstack/react-query";

import { fetchRelease, type InsightRelease } from "@/api/release-client";

export const releaseQuery = queryOptions({
  queryKey: ["release"],
  queryFn: fetchRelease,
  staleTime: Infinity,
  retry: false,
});

export function useRelease(): UseQueryResult<InsightRelease | null> {
  return useQuery(releaseQuery);
}
