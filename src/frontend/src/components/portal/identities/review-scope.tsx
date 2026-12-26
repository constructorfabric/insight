import { useRouterState } from "@tanstack/react-router";
import { PartyPopper, SearchX, TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { AttentionResponse, PersonSummary } from "@/api/identity-client";
import { IdentitiesEmpty } from "@/components/portal/identities/identities-empty";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { IdentityDrawer } from "@/components/portal/identities/identity-drawer";
import { MatchTable } from "@/components/portal/identities/match-table";
import { MatchTableLoading } from "@/components/portal/identities/match-table/loading";
import {
  firstRowAction,
  rowActionAt,
  rowActionOf,
} from "@/components/portal/identities/row-focus";
import { ReviewPanel } from "@/components/portal/identities/review-panel";
import { SelectionBar } from "@/components/portal/identities/selection-bar";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { Alert, AlertDescription, Button, Skeleton } from "@gears-frontx/ui-kit";
import type { DecidedAccount, Decision } from "@/lib/identities/decision";
import {
  accountSetKey,
  livePicks,
  matchRow,
  type MatchRow,
  type Picks,
  withPick,
} from "@/lib/identities/match-rows";
import { type ReviewRow, rowHoldingAccount } from "@/lib/identities/review-rows";
import { identitiesSubject } from "@/lib/portal/identities-path";
import { type DecideAccounts, useDecide } from "@/lib/identities/use-decide";
import type { ReviewQueue } from "@/lib/identities/use-review-queue";
import { type RowDrawer, useRowDrawer } from "@/lib/identities/use-row-drawer";

type FocusAfter = ({ kind: "row"; key: string; index: number } | { kind: "first"; view: string }) & {
  from: Element | null;
};

export interface ClearFilter {
  label: string;
  description: string;
  run: () => void;
}

interface ScopeProps {
  queue: ReviewQueue;
  rows: readonly ReviewRow[];
  shown: readonly ReviewRow[];
  sources: readonly string[];
  view: string;
  clear: ClearFilter;
  searchRef: React.RefObject<HTMLInputElement | null>;
}

function LoadFailed({ queue }: { queue: ReviewQueue }) {
  const { t } = useTranslation();
  return (
    <ComingSoon
      variant="card"
      state="error"
      label={t(
        queue.askedForMore
          ? "identities.review.longer_read_failed"
          : "identities.review.load_failed",
      )}
      onRetry={queue.retry}
    />
  );
}

export function ReviewScope(props: ScopeProps) {
  const [picks, setPicks] = useState<Picks>(new Map());
  const { queue, rows, shown, sources } = props;
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const review = identitiesSubject(pathname).review;
  const found = review ? rowHoldingAccount(rows, review) : undefined;
  const loadMore = queue.loadMore;
  const loadingMore = queue.loadingMore;
  const looking =
    Boolean(review) &&
    queue.data !== undefined &&
    found === undefined &&
    (loadMore !== null || loadingMore);
  useEffect(() => {
    if (!looking || loadingMore || !loadMore) return;
    loadMore();
  }, [looking, loadingMore, loadMore]);
  const drawer = useRowDrawer(rows, shown, queue.data !== undefined && !looking);
  const kept = queue.data ? livePicks(picks, new Set(rows.map(accountSetKey))) : null;
  const sourcesKey = sources.join(",");
  const [pickedSources, setPickedSources] = useState(sourcesKey);
  if (pickedSources !== sourcesKey) {
    setPickedSources(sourcesKey);
    setPicks(new Map());
  } else if (kept) {
    setPicks(kept);
  }

  if (drawer.denied) return <NoAccessPage />;
  if (looking) return <Loading />;
  if (queue.data) {
    return (
      <Workspace
        {...props}
        data={queue.data}
        drawer={drawer}
        picks={picks}
        onPick={(row, person) => setPicks((current) => withPick(current, accountSetKey(row), person))}
      />
    );
  }
  if (queue.attention.isError) {
    return (
      <div className="mx-auto w-full max-w-md p-8">
        <LoadFailed queue={queue} />
      </div>
    );
  }
  return <Loading />;
}

function Loading() {
  const { t } = useTranslation();
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
      <Skeleton className="h-5 w-80 max-w-full shrink-0" />
      <MatchTableLoading label={t("identities.table.label")} />
    </div>
  );
}

function Workspace({
  data,
  queue,
  rows,
  shown,
  sources,
  view,
  clear,
  searchRef,
  drawer,
  picks,
  onPick,
}: ScopeProps & {
  data: AttentionResponse;
  drawer: RowDrawer;
  picks: Picks;
  onPick: (row: MatchRow, person: PersonSummary | null) => void;
}) {
  const { t } = useTranslation();
  const decision = useDecide();
  const opened = drawer.row;
  const tableArea = useRef<HTMLDivElement>(null);
  const focusAfter = useRef<FocusAfter | null>(null);
  const [deciding, setDeciding] = useState<string | null>(null);
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const [shownView, setShownView] = useState(view);
  if (shownView !== view) {
    setShownView(view);
    setChecked(new Set());
  }

  const matchRows = shown.map((row) => matchRow(row, picks.get(accountSetKey(row)), t));
  const isChecked = (row: MatchRow) => checked.has(accountSetKey(row));
  const checkedRows = matchRows.filter(isChecked);
  if (checkedRows.length < checked.size) {
    setChecked(new Set(checkedRows.map(accountSetKey)));
  }

  // INVARIANT: reads the DOM, not `shown`, because the drawer asks for it while it unmounts, before this render's effects.
  const replacementAt = (index: number): HTMLElement | null => {
    const root = tableArea.current;
    return rowActionAt(root, index) ?? rowActionAt(root, index - 1) ?? searchRef.current;
  };
  const drawerFinalFocus = () => {
    const after = focusAfter.current;
    if (after?.kind !== "row" || rowActionOf(tableArea.current, after.key)) return true;
    return replacementAt(after.index) ?? true;
  };
  // SAFETY: a row action decides on Enter, so the focus moves only when it was lost or stayed where the decision started.
  const focusIsFree = (from: Element | null) => {
    const active = document.activeElement;
    return active === null || active === document.body || active === from;
  };
  useEffect(() => {
    const after = focusAfter.current;
    if (!after || opened) return;
    if (after.kind === "first") {
      const sameView = after.view === view;
      if (sameView && (decision.running || checkedRows.length > 0)) return;
      focusAfter.current = null;
      if (sameView && focusIsFree(after.from)) (firstRowAction(tableArea.current) ?? searchRef.current)?.focus();
      return;
    }
    // INVARIANT: the queue drops a decided row in a later render than the one where its decision stops running.
    if (shown.some((row) => row.key === after.key)) return;
    focusAfter.current = null;
    if (focusIsFree(after.from)) replacementAt(after.index)?.focus();
  });

  const decideRow = async (key: string, accounts: readonly DecidedAccount[], choice: Decision) => {
    if (decision.running) return null;
    const index = shown.findIndex((row) => row.key === key);
    focusAfter.current = { kind: "row", key, index, from: document.activeElement };
    setDeciding(key);
    const decided = shown.find((row) => row.key === key);
    const report = await decision.decide(accounts, choice);
    setDeciding(null);
    const rowStays = accounts.length < (decided?.accounts.length ?? 0);
    if (report?.failure !== null || rowStays) focusAfter.current = null;
    return report;
  };
  const decideMany: DecideAccounts = async (accounts, choice) => {
    if (decision.running) return null;
    const ticksStay = accounts.length < checkedRows.flatMap((row) => row.accounts).length;
    focusAfter.current = ticksStay ? null : { kind: "first", view, from: document.activeElement };
    const report = await decision.decide(accounts, choice);
    if (report?.failure !== null) focusAfter.current = null;
    return report;
  };
  const dropFirstTarget = () => {
    if (focusAfter.current?.kind === "first") focusAfter.current = null;
  };
  const check = (rows: readonly MatchRow[], on: boolean) => {
    dropFirstTarget();
    setChecked((current) => {
      const next = new Set(current);
      for (const key of rows.map(accountSetKey)) {
        if (on) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  };

  const { rates, truncated, items_truncated: itemsTruncated } = data;
  // INVARIANT: the rates cover every source, so a Sources filter labels them as such.
  const summary =
    sources.length > 0
      ? t("identities.summary.all_sources", { bound: rates.bound, observed: rates.observed, count: rates.excluded })
      : [
          t("identities.summary.bound", { bound: rates.bound, observed: rates.observed }),
          t("identities.summary.excluded", { count: rates.excluded }),
        ].join(" · ");

  return (
    <div ref={tableArea} className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
      {truncated ? (
        <Alert variant="destructive" role="status">
          <TriangleAlert />
          <AlertDescription>{t("identities.review.truncated")}</AlertDescription>
        </Alert>
      ) : null}
      {itemsTruncated && !truncated && (!queue.loadMore || data.items.length === 0) ? (
        <Alert role="status">
          <TriangleAlert />
          <AlertDescription>{t("identities.review.items_truncated")}</AlertDescription>
        </Alert>
      ) : null}
      <p className="shrink-0 text-sm text-muted-foreground">{summary}</p>

      {rows.length === 0 && !queue.loadMore && sources.length === 0 ? (
        <IdentitiesEmpty
          icon={<PartyPopper />}
          title={t("identities.review.empty_title")}
          description={t("identities.review.empty_description")}
        />
      ) : null}
      {(rows.length > 0 || (sources.length > 0 && !queue.loadMore)) && matchRows.length === 0 ? (
        <IdentitiesEmpty
          icon={<SearchX />}
          title={t("identities.review.no_matches_title")}
          description={clear.description}
          action={clear}
        />
      ) : null}
      {matchRows.length > 0 ? (
        <MatchTable
          label={t("identities.table.label")}
          rows={matchRows}
          ticks={{ isChecked, onCheck: check }}
          opened={opened?.key}
          running={decision.running}
          deciding={deciding}
          onPick={onPick}
          onDecide={(key, accounts, choice) => void decideRow(key, accounts, choice)}
          onOpen={(row) => drawer.open(row.accounts)}
          footer={
            checkedRows.length > 0 ? (
              <SelectionBar
                rows={checkedRows}
                running={decision.running}
                onDecide={decideMany}
                onClear={() => {
                  dropFirstTarget();
                  setChecked(new Set());
                  tableArea.current?.querySelector<HTMLElement>("thead [role=checkbox]")?.focus();
                }}
              />
            ) : null
          }
        />
      ) : null}
      {queue.loadMore ? (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="self-start"
          disabled={queue.loadingMore}
          onClick={queue.loadMore}
        >
          {t(queue.loadingMore ? "identities.review.loading_more" : "identities.review.load_more")}
        </Button>
      ) : null}

      <IdentityDrawer
        content={
          opened
            ? {
                title: opened.label,
                body: (
                  <ReviewPanel
                    key={opened.key}
                    row={opened}
                    running={decision.running}
                    onDecide={async (accounts, choice) => {
                      const report = await decideRow(opened.key, accounts, choice);
                      if (report?.failure === null) drawer.close();
                      return report;
                    }}
                  />
                ),
              }
            : null
        }
        finalFocus={drawerFinalFocus}
        onClose={drawer.close}
      />
    </div>
  );
}
