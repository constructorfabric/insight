import { useQuery } from "@tanstack/react-query";

import {
  listPeople,
  type PeopleListItem,
} from "@/api/identity-client";
import { useAuth } from "@/auth/use-auth";
import { sessionAuthorizationScope } from "@/auth/session-scope";
import { firstRead } from "@/queries/first-read";

const ROSTER_PAGE_SIZE = 500;

const ROSTER_STALE_TIME = 60 * 1000;

export interface VisibleRoster {
  roster: PeopleListItem[];
  isPending: boolean;
  isError: boolean;
  retry: () => void;
}

export async function collectRoster(signal?: AbortSignal): Promise<PeopleListItem[]> {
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
    ...firstRead(query),
    retry: () => void query.refetch(),
  };
}
