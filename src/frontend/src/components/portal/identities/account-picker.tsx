import { Search } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { AccountMatch } from "@/api/identity-client";
import { AccountSummary } from "@/components/portal/identities/account-summary";
import { InputGroup, InputGroupAddon, InputGroupInput, Item, Spinner } from "@gears-frontx/ui-kit";
import { useAutoLoadOnScroll } from "@/hooks/use-auto-load-on-scroll";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { accountKey } from "@/lib/identities/account-key";
import { searchListState } from "@/lib/identities/search-list";
import { singlePress } from "@/lib/identities/single-press";
import {
  listsAnyAccount,
  SEARCH_DEBOUNCE_MS,
  useAccountList,
} from "@/queries/identity-resolution";
import { cn } from "@/lib/utils";

export function AccountPicker({
  ref,
  onPick,
  excludeKeys = [],
  disabled = false,
  placeholder,
}: {
  ref?: React.Ref<HTMLInputElement>;
  onPick: (account: AccountMatch) => void;
  excludeKeys?: string[];
  disabled?: boolean;
  placeholder: string;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const debounced = useDebouncedValue(query, SEARCH_DEBOUNCE_MS);
  const search = useAccountList(debounced, "match");

  const excluded = new Set(excludeKeys);
  const asked = listsAnyAccount(debounced, "match");
  const items = asked
    ? (search.data?.pages ?? [])
        .flatMap((page) => page.items)
        .filter((item) => !excluded.has(accountKey(item)))
    : [];
  const { loading, answersPreviousTerm, unreadPage, noMatches } =
    searchListState(search, { query, debounced, asked, shown: items.length });
  const scroller = useRef<HTMLDivElement>(null);
  const loadMore = useAutoLoadOnScroll({
    hasNextPage: unreadPage,
    isFetchingNextPage: search.isFetchingNextPage,
    fetchNextPage: () => void search.fetchNextPage(),
    root: scroller,
  });

  return (
    <div className="flex min-h-0 flex-col gap-2">
      <InputGroup className="shrink-0">
        <InputGroupAddon>
          <Search />
        </InputGroupAddon>
        <InputGroupInput
          ref={ref}
          type="search"
          className={cn(loading && "[&::-webkit-search-cancel-button]:hidden")}
          placeholder={placeholder}
          aria-label={placeholder}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || query === "") return;
            event.stopPropagation();
            setQuery("");
          }}
        />
        {loading ? (
          <InputGroupAddon align="inline-end">
            <Spinner />
          </InputGroupAddon>
        ) : null}
      </InputGroup>
      {asked && search.isError ? (
        <p className="text-sm text-destructive">
          {t("identities.accounts.failed")}
        </p>
      ) : null}
      {noMatches ? (
        <p className="text-sm text-muted-foreground">
          {t("identities.accounts.no_matches")}
        </p>
      ) : null}
      {/* WORKAROUND: an IntersectionObserver only reports targets inside its root, so the marker stays inside the scroller. */}
      {items.length > 0 || unreadPage ? (
        <div ref={scroller} className="min-h-0 max-h-64 overflow-y-auto">
          <ul
            aria-busy={answersPreviousTerm}
            className={cn(
              "flex flex-col gap-1",
              answersPreviousTerm && "opacity-60"
            )}
          >
            {items.map((item) => (
              <li key={accountKey(item)}>
                <Item
                  size="sm"
                  render={
                    <button
                      type="button"
                      disabled={disabled}
                      {...singlePress(() => onPick(item))}
                    />
                  }
                >
                  <AccountSummary account={item} />
                </Item>
              </li>
            ))}
          </ul>
          {unreadPage ? (
            <p
              ref={loadMore}
              aria-live="polite"
              className="p-2 text-sm text-muted-foreground"
            >
              {search.isFetchingNextPage
                ? t("identities.accounts.loading_more")
                : null}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
