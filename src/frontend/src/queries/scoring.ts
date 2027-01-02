import { useQuery } from "@tanstack/react-query";

import { fetchScoreDetail, fetchScoreList } from "@/api/scoring-client";

export function useScoreList(role?: string) {
  return useQuery({
    queryKey: ["scoring", "list", role ?? ""],
    queryFn: () => (role ? fetchScoreList(role) : fetchScoreList()),
  });
}

export function useScoreDetail(personId: string | undefined, role?: string) {
  return useQuery({
    queryKey: ["scoring", "detail", personId, role ?? ""],
    queryFn: () =>
      role ? fetchScoreDetail(personId ?? "", role) : fetchScoreDetail(personId ?? ""),
    enabled: Boolean(personId),
  });
}
