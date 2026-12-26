import { useQuery, type QueryClient } from "@tanstack/react-query";

import {
  listPeople,
  type PeopleListItem,
} from "@/api/identity-client";
import { useAuth } from "@/auth/use-auth";
import { sessionAuthorizationScope } from "@/auth/session-scope";
import { normalizePersonId } from "@/lib/metrics/entity";

const ROSTER_PAGE_SIZE = 500;

const ROSTER_STALE_TIME = 60 * 1000;

export interface VisibleRoster {
  roster: PeopleListItem[];
  isPending: boolean;
  isError: boolean;
  retry: () => void;
}

async function collectRoster(signal: AbortSignal): Promise<PeopleListItem[]> {
  const roster: PeopleListItem[] = [];
  const cursors = new Set<string>();
  let cursor: string | undefined;

  while (true) {
    const answered = await listPeople(
      {
        cursor,
        limit: ROSTER_PAGE_SIZE,
      },
      signal,
    );
    roster.push(...answered.items);

    const nextCursor = answered.next_cursor ?? undefined;
    if (!nextCursor) return roster;
    if (cursors.has(nextCursor)) {
      throw new Error("People listing returned a repeated cursor");
    }

    cursors.add(nextCursor);
    cursor = nextCursor;
  }
}

export function useVisibleRoster(enabled: boolean): VisibleRoster {
  const { session } = useAuth();
  const sessionScope = sessionAuthorizationScope(session);
  const query = useQuery({
    queryKey: ["identity", "visible-roster", sessionScope],
    queryFn: ({ signal }) => collectRoster(signal),
    staleTime: ROSTER_STALE_TIME,
    enabled: enabled && sessionScope != null,
  });

  return {
    roster: query.data ?? [],
    isPending: query.isPending,
    isError: query.isError,
    retry: () => void query.refetch(),
  };
}

export async function settledVisibleIds(
  queryClient: QueryClient,
): Promise<ReadonlySet<string> | undefined> {
  const queries = queryClient.getQueryCache().findAll({
    queryKey: ["identity", "visible-roster"],
  });
  if (queries.length > 0) {
    await Promise.all(
      queries.map(async (query) => {
        if (query.state.status === "pending" || query.state.fetchStatus === "fetching") {
          await queryClient
            .ensureQueryData({
              queryKey: query.queryKey,
              queryFn: ({ signal }) => collectRoster(signal),
            })
            .catch(() => undefined);
        }
      }),
    );
    const settled = queries
      .map((query) => queryClient.getQueryData<PeopleListItem[]>(query.queryKey))
      .find((rows) => rows !== undefined);
    if (!settled) return undefined;
    return new Set(settled.map((person) => normalizePersonId(person.person_id)));
  }
  try {
    const rows = await collectRoster(new AbortController().signal);
    return new Set(rows.map((person) => normalizePersonId(person.person_id)));
  } catch {
    return undefined;
  }
}
