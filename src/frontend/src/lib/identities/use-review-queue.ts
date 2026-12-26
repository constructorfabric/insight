import { useState } from "react";

import { QUEUE_FIRST_PAGE, QUEUE_MAX_ITEMS } from "@/api/identity-client";
import { useAttention } from "@/queries/identity-resolution";

export type ReviewQueue = ReturnType<typeof useReviewQueue>;

export function useReviewQueue(sources: readonly string[]) {
  const [readLength, setReadLength] = useState(QUEUE_FIRST_PAGE);
  const attention = useAttention(readLength, sources);
  // SAFETY: rows of a failed read can be stale, and a decision on a stale row has no undo.
  const data = attention.isError ? undefined : attention.data;

  const askedForMore = readLength > QUEUE_FIRST_PAGE;
  const capped = data?.items_truncated === true;
  return {
    attention,
    data,
    capped,
    askedForMore,
    loadingMore: attention.isFetching && attention.isPlaceholderData,
    loadAll:
      capped && readLength < QUEUE_MAX_ITEMS ? () => setReadLength(QUEUE_MAX_ITEMS) : null,
    loadMore:
      capped && readLength < QUEUE_MAX_ITEMS
        ? () => setReadLength((asked) => Math.min(asked * 2, QUEUE_MAX_ITEMS))
        : null,
    retry: () => {
      if (askedForMore) setReadLength(QUEUE_FIRST_PAGE);
      else void attention.refetch();
    },
  };
}
