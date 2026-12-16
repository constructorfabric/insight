interface PagedSearch {
  data?: unknown;
  isFetching: boolean;
  isFetchingNextPage: boolean;
  isPlaceholderData: boolean;
  hasNextPage: boolean;
}

export interface SearchListState {
  loading: boolean;
  answersPreviousTerm: boolean;
  unreadPage: boolean;
  noMatches: boolean;
}

export function searchListState(
  list: PagedSearch,
  {
    query,
    debounced,
    asked,
    shown,
  }: { query: string; debounced: string; asked: boolean; shown: number }
): SearchListState {
  const loading = list.isFetching && !list.isFetchingNextPage;
  const answersPreviousTerm = query !== debounced || (asked && list.isPlaceholderData);
  const unreadPage = asked && list.hasNextPage && !answersPreviousTerm;

  return {
    loading,
    answersPreviousTerm,
    unreadPage,
    noMatches:
      asked &&
      list.data !== undefined &&
      shown === 0 &&
      !loading &&
      !answersPreviousTerm &&
      !list.hasNextPage,
  };
}
