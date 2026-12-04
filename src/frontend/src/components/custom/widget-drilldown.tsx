import { useMemo, useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { ArrowLeft, Maximize2, Minimize2 } from "lucide-react";

import type {
  DrilldownPoint,
  DrilldownSort,
  Widget,
} from "@/api/custom-client";
import { MetricName } from "@/components/custom/metric-name";
import { refusal } from "@/components/custom/refusal";
import { MetricEvidenceTable } from "@/components/metric-evidence-table";
import {
  MetricSummary,
  WidgetSummary,
} from "@/components/custom/definition-summary";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@gears-frontx/ui-kit";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import {
  drawable,
  leading,
  namedColumn,
  pointText,
  refusedForRebuiltSource,
} from "@/lib/custom/drilldown";
import { nextSort } from "@/lib/metrics/evidence-rows";
import {
  dashboardWidgetsQuery,
  drilldownPagesQuery,
  metricQuery,
} from "@/queries/custom";
import { useIsAdmin } from "@/queries/identity-me";
import type { RunOptions } from "@/api/custom-client";
import { TEXT_BODY, TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

type View =
  { kind: "rows" } | { kind: "widget" } | { kind: "metric"; id: string };

export type ClickedMark =
  { kind: "point"; point: DrilldownPoint } | { kind: "unread" };

const BESIDE_KIT_CLOSE_BUTTON = "absolute top-4 right-14";

export function WidgetDrilldown({
  dashboard,
  widgetId,
  widget,
  name,
  label,
  open,
  onOpenChange,
  options,
  note,
  mark,
}: {
  dashboard: string;
  widgetId: string;
  widget: Widget;
  name: string;
  label: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  options?: RunOptions;
  note?: string;
  mark?: ClickedMark;
}) {
  const { isAdmin } = useIsAdmin();
  const [view, setView] = useState<View>({ kind: "rows" });
  const [filling, setFilling] = useState(false);
  const [allRows, setAllRows] = useState(false);

  function change(next: boolean) {
    if (!next) {
      setView({ kind: "rows" });
      setFilling(false);
      setAllRows(false);
    }
    onOpenChange(next);
  }

  const heading =
    view.kind === "rows" ? (
      label
    ) : view.kind === "widget" ? (
      name
    ) : (
      <MetricName id={view.id} />
    );

  return (
    <Dialog open={open} onOpenChange={change}>
      <DialogContent
        className={cn(
          filling
            ? "h-[96vh] w-[98vw] max-w-[98vw] content-start"
            : "w-[min(96vw,80rem)] max-w-[min(96vw,80rem)]"
        )}
      >
        <DialogHeader>
          <DialogTitle className="flex min-w-0 items-center gap-2">
            {view.kind === "rows" ? null : (
              <Button
                variant="ghost"
                size="sm"
                aria-label="Back to the rows"
                onClick={() => setView({ kind: "rows" })}
                icon={<ArrowLeft />}
              />
            )}
            <span className="min-w-0 truncate">{heading}</span>
            <Button
              variant="ghost"
              className={cn(BESIDE_KIT_CLOSE_BUTTON, "z-[2] w-9")}
              aria-pressed={filling}
              aria-label={
                filling ? "Shrink the dialog back" : "Fill the window"
              }
              onClick={() => setFilling((was) => !was)}
              icon={filling ? <Minimize2 /> : <Maximize2 />}
            />
          </DialogTitle>
          {view.kind === "rows" ? null : (
            <DialogDescription>
              {view.kind === "widget"
                ? "The widget, as it is stored."
                : "The metric, as it is stored."}
            </DialogDescription>
          )}
        </DialogHeader>

        {open && view.kind === "rows" ? (
          <>
            {note ? <p className={TEXT_LABEL}>{note}</p> : null}
            <Rows
              dashboard={dashboard}
              widgetId={widgetId}
              widget={widget}
              options={options}
              filling={filling}
              point={
                !allRows && mark?.kind === "point" ? mark.point : undefined
              }
              unread={mark?.kind === "unread"}
              onShowAll={() => setAllRows(true)}
            />
            {isAdmin ? (
              <Definitions widget={widget} name={name} onOpen={setView} />
            ) : null}
          </>
        ) : null}
        {view.kind === "widget" ? (
          <WidgetSummary widget={widget} linkMetric={false} />
        ) : null}
        {view.kind === "metric" ? <StoredMetric id={view.id} /> : null}
      </DialogContent>
    </Dialog>
  );
}

function Definitions({
  widget,
  name,
  onOpen,
}: {
  widget: Widget;
  name: string;
  onOpen: (view: View) => void;
}) {
  const metrics = [widget.metric, widget.detail].filter(
    (metric, index, all): metric is string =>
      Boolean(metric) && all.indexOf(metric) === index
  );

  return (
    <div
      className={cn(TEXT_LABEL, "flex flex-wrap items-center gap-x-4 gap-y-1")}
    >
      <span className="flex items-center gap-1">
        Widget
        <DefinitionButton onClick={() => onOpen({ kind: "widget" })}>
          {name}
        </DefinitionButton>
      </span>
      <span className="flex items-center gap-1">
        {metrics.length > 1 ? "Metrics" : "Metric"}
        {metrics.map((metric) => (
          <DefinitionButton
            key={metric}
            onClick={() => onOpen({ kind: "metric", id: metric })}
          >
            <MetricName id={metric} />
          </DefinitionButton>
        ))}
      </span>
    </div>
  );
}

function DefinitionButton({
  children,
  onClick,
}: {
  children: React.ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="underline decoration-dotted underline-offset-4"
    >
      {children}
    </button>
  );
}

function StoredMetric({ id }: { id: string }) {
  const definition = useQuery(metricQuery(id));

  if (definition.isPending) return <CenteredSpinner className="min-h-40" />;
  if (definition.isError || !definition.data) {
    return (
      <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
        {refusal(definition.error, "That metric is not there.")}
      </p>
    );
  }

  return <MetricSummary definition={definition.data.definition} />;
}

const MAX_PAGES = 50;

function Rows({
  dashboard,
  widgetId,
  widget,
  options,
  filling,
  point,
  unread,
  onShowAll,
}: {
  dashboard: string;
  widgetId: string;
  widget: Widget;
  options?: RunOptions;
  filling: boolean;
  point?: DrilldownPoint;
  unread: boolean;
  onShowAll: () => void;
}) {
  const widgets = useQuery(dashboardWidgetsQuery(dashboard));
  const [sort, setSort] = useState<DrilldownSort | null>(null);
  const [lead, setLead] = useState<string>();

  const listed = widgets.data?.find((drawn) => drawn.id === widgetId);
  const clocked = widget.detail
    ? listed?.detail_windowed === true
    : Boolean(listed?.clock);
  const windowed = options && clocked;
  const pages = useInfiniteQuery({
    ...drilldownPagesQuery(dashboard, widgetId, {
      ...(windowed ? options : {}),
      ...(sort ? { sort } : {}),
      ...(point ? { point } : {}),
    }),
    enabled: widgets.isSuccess,
  });

  const columns = useMemo(
    () => (pages.data?.pages[0]?.columns ?? []).map(namedColumn),
    [pages.data]
  );
  const rows = useMemo(
    () =>
      pages.data?.pages.flatMap((page) =>
        page.rows.map((row) => drawable(row, columns))
      ) ?? [],
    [pages.data, columns]
  );
  const shownSort = pages.data?.pages[0]?.selection.sort ?? null;
  // INVARIANT: the column of the first sort keeps its place when the reader sorts by another one.
  const leadKey = lead ?? (sort === null ? shownSort?.key : undefined);
  const applied = pages.data?.pages[0]?.selection.point ?? {};
  const pageLimitReached =
    (pages.data?.pages.length ?? 0) >= MAX_PAGES && pages.hasNextPage;

  const showAll = (
    <Button type="button" variant="outline" size="sm" onClick={onShowAll}>
      Show all rows
    </Button>
  );
  const unnarrowed =
    unread || (point !== undefined && Object.keys(applied).length === 0);
  const narrowed =
    Object.keys(applied).length > 0 ? (
      <div
        className={cn(
          TEXT_LABEL,
          "flex flex-wrap items-center gap-x-3 gap-y-1"
        )}
      >
        <span>
          {rows.length === 0
            ? `No rows where ${pointText(applied, widget, listed?.labels)}.`
            : `Rows where ${pointText(applied, widget, listed?.labels)}`}
        </span>
        {showAll}
      </div>
    ) : unnarrowed ? (
      <p className={TEXT_LABEL}>
        Couldn't narrow the rows to the clicked mark, so all rows show.
      </p>
    ) : null;

  if (widgets.isError) {
    return (
      <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
        {refusal(widgets.error, "Couldn't load the widgets.")}
      </p>
    );
  }
  if (widgets.isPending || pages.isPending)
    return <CenteredSpinner className="min-h-40" />;
  if (pages.isError && !pages.data) {
    return (
      <div className="flex flex-col items-start gap-2">
        <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
          {refusal(pages.error, "The metric could not be run.")}
        </p>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => void pages.refetch()}
          >
            Retry
          </Button>
          {point ? showAll : null}
        </div>
      </div>
    );
  }
  if (rows.length === 0 && !pages.isFetching) {
    return narrowed ?? <p className={TEXT_BODY}>No data.</p>;
  }

  return (
    <div
      className={cn(
        "relative flex min-w-0 flex-col gap-2",
        filling ? "h-[calc(96vh-11rem)]" : "h-[60vh]"
      )}
    >
      {narrowed}
      {/* INVARIANT: the key changes with the narrowing, so "Show all rows" draws the rows from the top. */}
      <MetricEvidenceTable
        key={point ? "narrowed" : "all"}
        metricKey={null}
        rows={rows}
        columns={leading(columns, leadKey)}
        sort={shownSort}
        onSortChange={(key) => {
          if (sort === null && shownSort) setLead(shownSort.key);
          setSort(nextSort(shownSort, key));
        }}
        fetchNextPage={() =>
          refusedForRebuiltSource(pages.error)
            ? pages.refetch()
            : pages.fetchNextPage()
        }
        hasNextPage={pages.hasNextPage && !pageLimitReached}
        isFetchingNextPage={pages.isFetchingNextPage}
        reordering={pages.isFetching && !pages.isFetchingNextPage}
        nextPageError={pages.isFetchNextPageError}
        pageLimitReached={pageLimitReached}
        numbered
      />
    </div>
  );
}
