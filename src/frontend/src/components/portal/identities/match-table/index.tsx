import { useVirtualizer, type Virtualizer } from "@tanstack/react-virtual";
import { useEffect, useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";

import { Checkbox, Table, TableBody, TableCell, TableRow } from "@gears-frontx/ui-kit";
import type { MatchRow } from "@/lib/identities/match-rows";
import { useShellLayout } from "@/lib/portal/use-shell-layout";

import { MatchCells, type RowHandlers } from "./cells";
import { MatchHeader } from "./header";
import { CELL, NARROW_ROW } from "./layout";
import { useStackedScroller } from "./use-stacked-scroller";

const ROW_PX = 53;
const STACKED_ROW_PX = 93;
const LOAD_AHEAD_ROWS = 10;

interface Ticks {
  isChecked: (row: MatchRow) => boolean;
  onCheck: (rows: readonly MatchRow[], on: boolean) => void;
}

interface NextPage {
  hasNext: boolean;
  loading: boolean;
  load: () => void;
}

interface MatchTableProps extends RowHandlers {
  label: string;
  rows: readonly MatchRow[];
  ticks?: Ticks;
  inlineAction?: boolean;
  opened?: string | null;
  next?: NextPage;
  footer?: React.ReactNode;
  className?: string;
}

export function MatchTable({
  label,
  rows,
  ticks,
  inlineAction = false,
  opened = null,
  next,
  footer = null,
  className = "",
  ...handlers
}: MatchTableProps) {
  const { t } = useTranslation();
  const stacked = useShellLayout() === "phone";
  const { scroller, rowsTop, setViewport, setFooterBox } = useStackedScroller(stacked);
  const virtualizerRef = useRef<Virtualizer<HTMLElement, Element>>(null);
  useLayoutEffect(() => {
    // WORKAROUND: runs before the virtualizer's effect, which writes its offset into a new scroller; with none, it reads the new scroller's offset.
    if (virtualizerRef.current) virtualizerRef.current.scrollOffset = null;
  }, [scroller]);
  const virtualizer = useVirtualizer({
    count: rows.length,
    // WORKAROUND: the virtualizer starts once its scroller is known, at that scroller's offset, so mounting never scrolls the page.
    enabled: scroller !== null,
    getScrollElement: () => scroller,
    initialOffset: () => scroller?.scrollTop ?? 0,
    scrollMargin: rowsTop,
    estimateSize: () => (stacked ? STACKED_ROW_PX : ROW_PX),
    overscan: 10,
    getItemKey: (index) => rows[index]?.key ?? index,
  });
  useLayoutEffect(() => {
    virtualizerRef.current = virtualizer;
  }, [virtualizer]);
  const items = virtualizer.getVirtualItems();
  const lastShown = items.at(-1)?.index ?? -1;

  useEffect(() => {
    if (!next?.hasNext || next.loading || lastShown < rows.length - LOAD_AHEAD_ROWS) return;
    next.load();
  });

  const ticked = ticks ? rows.filter(ticks.isChecked).length : 0;
  const layout = ticks ? NARROW_ROW.ticked : inlineAction ? NARROW_ROW.inline : NARROW_ROW.plain;

  return (
    // INVARIANT: the wrapper stays when the footer comes and goes, so the table keeps its scroll and focus.
    <div className="flex min-h-0 flex-col">
      <Table
        label={label}
        role="table"
        // INVARIANT: ARIA counts the header as row 1, so the data starts at 2.
        aria-rowcount={rows.length + 1}
        // INVARIANT: compact cells grow with their content, so `measureElement` reads the real height of a row.
        density="compact"
        containerRef={setViewport}
        containerClassName={`@container min-h-0 overflow-auto rounded-lg border max-md:overflow-visible ${footer ? "rounded-b-none" : ""} ${className}`}
        className="grid min-w-full"
      >
        <MatchHeader
          inlineAction={inlineAction}
          check={
            ticks ? (
              <Checkbox
                checked={ticked > 0 && ticked === rows.length}
                indeterminate={ticked > 0 && ticked < rows.length}
                onCheckedChange={(on) => ticks.onCheck(rows, on)}
                aria-label={t("identities.table.select_all")}
              />
            ) : null
          }
        />
        <TableBody role="rowgroup" className="relative grid" style={{ height: virtualizer.getTotalSize() }}>
          {items.map((item) => {
            const row = rows[item.index];
            if (!row) return null;
            const checked = ticks?.isChecked(row) ?? false;
            return (
              <TableRow
                key={item.key}
                role="row"
                aria-rowindex={item.index + 2}
                data-index={item.index}
                data-state={checked ? "selected" : undefined}
                ref={virtualizer.measureElement}
                className={`absolute top-0 left-0 grid w-full ${layout}`}
                style={{ transform: `translateY(${item.start - rowsTop}px)` }}
              >
                {ticks ? (
                  <TableCell role="cell" className={CELL.check}>
                    <Checkbox
                      checked={checked}
                      onCheckedChange={(on) => ticks.onCheck([row], on)}
                      aria-label={t("identities.review.select_row", { label: row.label })}
                    />
                  </TableCell>
                ) : null}
                <MatchCells row={row} opened={row.key === opened} inlineAction={inlineAction} {...handlers} />
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
      {footer ? (
        <div
          ref={setFooterBox}
          className="shrink-0 rounded-b-lg border border-t-0 bg-background px-4 py-1.5 max-md:sticky max-md:bottom-0 max-md:z-10"
        >
          {footer}
        </div>
      ) : null}
    </div>
  );
}
