import { useNavigate } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";

import { FindScope } from "@/components/portal/identities/find-scope";
import { KindChips } from "@/components/portal/identities/kind-chips";
import { type ClearFilter, ReviewScope } from "@/components/portal/identities/review-scope";
import { SourceFilter } from "@/components/portal/source-filter";
import {
  Badge,
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
  Tabs,
  TabsList,
  TabsTrigger,
} from "@gears-frontx/ui-kit";
import {
  inReviewKind,
  matchesReviewSearch,
  reviewKindCounts,
  reviewRows,
} from "@/lib/identities/review-rows";
import { formatSources, normalizeSources, parseSources } from "@/lib/identities/sources";
import { useViewer } from "@/auth";
import { pageKey, rememberChoice, rememberVisitSearch, usePagePath } from "@/lib/portal/portal-choices";
import { useReviewQueue } from "@/lib/identities/use-review-queue";
import { DEFAULT_SCOPE, parseScope, SCOPES } from "@/lib/portal/identity-scopes";
import {
  type IdentitiesSearch,
  usePortalSearch,
  useSetPortalSearch,
} from "@/lib/portal/portal-search";
import { MAX_SEARCH_CHARS, useAccountSources } from "@/queries/identity-resolution";

export function Workbench({ scope }: { scope?: string }) {
  const { t } = useTranslation();
  const { personId } = useViewer();
  const path = usePagePath();
  const navigate = useNavigate();
  const active = parseScope(scope) ?? DEFAULT_SCOPE;
  const { src, find, kind: kindParam } = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const searchField = useRef<HTMLInputElement>(null);
  const query = find ?? "";
  const sources = useMemo(() => parseSources(src), [src]);
  const kind = kindParam ?? "all";
  const queue = useReviewQueue(sources);
  const observedSources = useAccountSources();
  const searchLabel = t(active === "find" ? "identities.find.search" : "identities.search");
  const searchPlaceholder = t(
    active === "find" ? "identities.find.search_placeholder" : "identities.search_placeholder",
  );

  const rows = useMemo(() => reviewRows(queue.data?.items ?? []), [queue.data]);
  const rowCount = queue.data ? `${rows.length}${queue.capped ? "+" : ""}` : null;
  const searched = useMemo(
    () => rows.filter((row) => matchesReviewSearch(row, query)),
    [rows, query],
  );
  const shown = useMemo(() => searched.filter((row) => inReviewKind(row, kind)), [searched, kind]);

  const clearSearch = () => {
    setSearch({ find: undefined }, { replace: true });
    rememberVisitSearch(personId, path, "");
    searchField.current?.focus();
  };
  const clearFilter: ClearFilter =
    rows.length === 0
      ? {
          label: t("identities.review.clear_sources"),
          description: t("identities.review.no_matches_sources"),
          run: () => {
            setSearch({ src: undefined });
            rememberChoice(personId, "src", undefined, pageKey(path));
            searchField.current?.focus();
          },
        }
      : query
        ? {
            label: t("identities.clear_search"),
            description: t(kind === "all" ? "identities.review.no_matches_search" : "identities.review.no_matches"),
            run: clearSearch,
          }
        : {
            label: t("identities.review.all_reasons"),
            description: t("identities.review.no_matches_reason"),
            run: () => {
              setSearch({ kind: undefined }, { replace: true });
              rememberChoice(personId, "kind", undefined, pageKey(path));
              searchField.current?.focus();
            },
          };

  const openScope = (next: string) => {
    const search = (prev: IdentitiesSearch) => ({ find: prev.find, src: prev.src });
    void navigate(
      next === DEFAULT_SCOPE
        ? { to: "/manage/identities", search }
        : { to: "/manage/identities/$mode", params: { mode: next }, search },
    );
  };

  return (
    <div
      data-testid="page-manage-identities"
      className={`flex w-full flex-1 flex-col gap-4 p-6 ${active === "review" ? "md:min-h-0" : ""}`}
    >
      <header className="shrink-0">
        <h1 className="text-lg font-semibold tracking-tight">{t("identities.title")}</h1>
        <p className="text-sm text-muted-foreground">{t("identities.subtitle")}</p>
      </header>

      <Tabs value={active} onValueChange={(next) => openScope(String(next))} className="shrink-0">
        <TabsList variant="line">
          {SCOPES.map((each) => (
            <TabsTrigger key={each} value={each}>
              {t(`identities.scopes.${each}`)}{" "}
              {each === "review" && rowCount ? <Badge variant="secondary">{rowCount}</Badge> : null}
            </TabsTrigger>
          ))}
        </TabsList>
      </Tabs>

      <div className="@container flex shrink-0 flex-wrap items-center gap-2">
        {active === "review" ? (
          <KindChips
            counts={queue.data ? reviewKindCounts(searched) : null}
            active={kind}
            onChange={(next) => {
              const kind = next === "all" ? undefined : next;
              setSearch({ kind }, { replace: true });
              rememberChoice(personId, "kind", kind, pageKey(path));
            }}
          />
        ) : null}
        <div className="flex w-full items-center gap-2 @3xl:ms-auto @3xl:w-auto">
          <InputGroup className="min-w-0 flex-1 @3xl:w-64 @3xl:flex-none">
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              ref={searchField}
              type="search"
              value={query}
              onChange={(event) => {
                setSearch({ find: event.target.value || undefined }, { replace: true });
                rememberVisitSearch(personId, path, event.target.value);
              }}
              placeholder={searchPlaceholder}
              aria-label={searchLabel}
              maxLength={MAX_SEARCH_CHARS}
            />
          </InputGroup>
          <SourceFilter
            sources={normalizeSources([...(observedSources.data ?? []), ...sources])}
            picked={sources}
            failed={observedSources.isError}
            onChange={(next) => {
              const src = formatSources(next);
              setSearch({ src });
              rememberChoice(personId, "src", src, pageKey(path));
            }}
          />
        </div>
      </div>

      {active === "review" ? (
        <ReviewScope
          queue={queue}
          rows={rows}
          shown={shown}
          sources={sources}
          view={`${query}\n${sources.join(",")}\n${kind}`}
          clear={clearFilter}
          searchRef={searchField}
        />
      ) : null}
      {active === "find" ? (
        <FindScope
          query={query}
          sources={sources}
          searchRef={searchField}
          onClearSearch={clearSearch}
        />
      ) : null}
    </div>
  );
}
