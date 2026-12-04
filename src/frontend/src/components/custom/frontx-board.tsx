import {
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import * as Sentry from "@sentry/react";
import { Table2 } from "lucide-react";
import {
  Dashboard,
  DashboardRoot,
  loadWidgetParts,
  type CellAction,
  type CellActionTarget,
  type CellFailureReport,
  type DashboardHost,
  type FrameTexts,
  type MarkPick,
} from "@gears-frontx/frontx-dashboard-root";

import {
  isBusy,
  type DashboardRead,
  type DashboardWidget,
  type RunOptions,
} from "@/api/custom-client";
import { useWidgetMenu } from "@/hooks/use-widget-menu";
import {
  ALL_TIME,
  cellRuns,
  readsLastPeriod,
  runOptions,
} from "@/lib/custom/board-range";
import { dashboardAllows } from "@/lib/custom/dashboard-access";
import {
  frontxBoard,
  type FrontxAnswer,
  type FrontxBoard as Drawn,
} from "@/lib/custom/frontx-board";
import {
  cellAnswer,
  lastPeriodRows,
  type PeriodRows,
} from "@/lib/custom/frontx-runs";
import { markPoint } from "@/lib/custom/mark-point";
import { bucketGrain } from "@/lib/custom/time-range";
import {
  dashboardWidgetResultQuery,
  dashboardWidgetsQuery,
} from "@/queries/custom";
import { useIsAdmin } from "@/queries/identity-me";
import { queryClient } from "@/query-client";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { refusal } from "@/components/custom/refusal";
import {
  WidgetDrilldown,
  type ClickedMark,
} from "@/components/custom/widget-drilldown";

const WIDGET_LIST = "/widgets/widgets.json";

let shown: Drawn & { id: string; key: string } = {
  id: "",
  key: "",
  dashboardId: "",
  file: { types: [], instances: [] },
  runs: new Map(),
  widgets: new Map(),
  places: new Map(),
};

// INVARIANT: FrontX hands a pick the answer object this host returned, so a lookup by identity proves its shape.
const answers = new WeakMap<object, FrontxAnswer>();

const answerOf = (value: unknown): FrontxAnswer | undefined =>
  typeof value === "object" && value !== null ? answers.get(value) : undefined;

const host: DashboardHost = {
  loadFile: async (signal) => {
    const { file } = shown;
    return [
      file,
      ...(await loadWidgetParts(WIDGET_LIST, signal, location.href)),
    ];
  },
  request: async ({ path, body }) => {
    const run = shown.runs.get(path);
    if (!run)
      throw new Error("The shown board has no widget that runs at this path.");

    // INVARIANT: a run body is the one runRequest builds plus the range that FrontX adds, so the cache key matches the current renderer's.
    const options = body as RunOptions | undefined;
    const ran = (asked: RunOptions | undefined) =>
      queryClient.query(
        dashboardWidgetResultQuery(run.dashboard, run.widget.id, asked)
      );
    // INVARIANT: a failed previous or periods run drops only its part: the change or sparkline of a stat, the period before of a chart, or the trends of a table.
    const optional = (asked: RunOptions | undefined) =>
      asked && ran(asked).catch(() => null);

    const runs = cellRuns(run.widget, options);
    const [drawn, previous, periods] = await Promise.all([
      ran(runs.drawn),
      optional(runs.previous),
      optional(runs.periods),
    ]);
    // INVARIANT: a run buckets by the grain its metric fixes, or else by the grain of its range, as the service does.
    const grain = run.widget.grain ?? bucketGrain(options?.range ?? ALL_TIME);
    const answer = {
      ...cellAnswer(run.widget, { drawn, previous, periods }, grain),
      grain,
    };
    answers.set(answer, answer);
    return answer;
  },
};

// SAFETY: the report leaves out the reason message. It can quote answer values and host error text, and FrontX writes it to the console.
function reportFailure({
  dashboardId,
  widgetId,
  widgetType,
  role,
  reason,
}: CellFailureReport): void {
  const current = dashboardId === shown.dashboardId;
  // WORKAROUND: Sentry drops an event with the same message and fingerprint as the event before it, so the message names the cell.
  Sentry.captureMessage(`A FrontX dashboard cell failed: ${widgetId}`, {
    level: "error",
    fingerprint: ["frontx-cell-failure", reason.kind],
    tags: {
      "frontx.failure_kind": reason.kind,
      "frontx.role": role,
      "frontx.widget_type": widgetType,
      "insight.dashboard_id": current ? shown.id : undefined,
      "insight.widget_id": current
        ? shown.widgets.get(widgetId)?.id
        : undefined,
    },
  });
}

// INVARIANT: useSyncExternalStore compares snapshots by identity, so the busy widgets come as one string.
function busyRuns(
  widgets: Iterable<DashboardWidget>,
  dashboard: string,
  range: string | undefined
): string {
  return [...new Set(widgets)]
    .filter((widget) => {
      const { queryKey } = dashboardWidgetResultQuery(
        dashboard,
        widget.id,
        cellRuns(widget, runOptions(widget, range)).drawn
      );
      return isBusy(queryClient.getQueryState(queryKey)?.error);
    })
    .map((widget) => widget.id)
    .join("\n");
}

function drilldownRows(
  dashboard: string,
  widget: DashboardWidget,
  range: string | undefined
): PeriodRows {
  const options = runOptions(widget, range);
  if (!readsLastPeriod(widget)) return { options };

  const { queryKey } = dashboardWidgetResultQuery(
    dashboard,
    widget.id,
    cellRuns(widget, options).drawn
  );
  const result = queryClient.getQueryData(queryKey);
  return result ? lastPeriodRows(options, result) : { options };
}

const subscribeRuns = (onChange: () => void) =>
  queryClient.getQueryCache().subscribe(onChange);

const DRAW_FAILED = "Couldn't draw this widget.";

function failureTexts(admin: boolean): FrameTexts["cannotBeShownFor"] {
  return {
    ...(admin ? { request: "The metric could not be run." } : {}),
    transform: DRAW_FAILED,
    data: DRAW_FAILED,
    render_widget: DRAW_FAILED,
  };
}

let root: DashboardRoot | undefined;

const appRoot = () =>
  (root ??= new DashboardRoot({
    host,
    onFailure: reportFailure,
    keepWhileReloading: true,
  }));

function subscribeTheme(onChange: () => void): () => void {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
  return () => observer.disconnect();
}

function useAppliedTheme(): string {
  return useSyncExternalStore(
    subscribeTheme,
    () => document.documentElement.dataset.theme ?? "light"
  );
}

interface FrontxBoardProps {
  id: string;
  read: DashboardRead;
  range: string | undefined;
}

export default function FrontxBoard({ id, read, range }: FrontxBoardProps) {
  const { t, i18n } = useTranslation();
  const { isAdmin } = useIsAdmin();
  const widgets = useQuery(dashboardWidgetsQuery(id));
  const theme = useAppliedTheme();
  const [drilldown, setDrilldown] = useState<{
    widget: DashboardWidget;
    open: boolean;
    mark?: ClickedMark;
  }>();
  const editable = dashboardAllows(read.access).edit;
  const widgetMenu = useWidgetMenu(id, read);
  const board = useMemo(() => {
    if (!widgets.data) return undefined;
    const drawn = frontxBoard(id, read, widgets.data, range);
    return { ...drawn, id, key: JSON.stringify(drawn.file.instances) };
  }, [id, read, widgets.data, range]);
  // WORKAROUND: the React Compiler keeps a FrontX cell's actions until cellActions changes, so a run that turns busy must change it.
  const busy = new Set(
    useSyncExternalStore(subscribeRuns, () =>
      board ? busyRuns(board.widgets.values(), id, range) : ""
    ).split("\n")
  );

  // INVARIANT: a layout effect, so the shown file changes before the dashboard's own effect reads it.
  useLayoutEffect(() => {
    if (!board || board.key === shown.key) return;
    shown = board;
    appRoot().reload();
  }, [board]);

  if (widgets.isError) {
    return (
      <ComingSoon
        variant="card"
        state="error"
        label={refusal(widgets.error, "Couldn't load the widgets.")}
        onRetry={() => void widgets.refetch()}
      />
    );
  }
  if (!board) return <CenteredSpinner className="min-h-40" />;

  const details = ({ widgetId }: CellActionTarget): CellAction[] => {
    const widget = board.widgets.get(widgetId);
    // INVARIANT: the drilldown sends no query to a warehouse that refused this widget's run as busy, and reads nothing for a metric with no records of its own.
    if (!widget || busy.has(widget.id) || widget.records === false) return [];

    return [
      {
        label: "Details",
        icon: <Table2 />,
        onSelect: () => setDrilldown({ widget, open: true }),
      },
    ];
  };

  const more = ({ widgetId }: CellActionTarget): CellAction[] => {
    const widget = board.widgets.get(widgetId);
    const place = board.places.get(widgetId);
    if (!editable || !widget || place === undefined) return [];

    return [widgetMenu.action(widget, place, board.key)];
  };

  const openMark = ({ widgetId, mark, answer }: MarkPick) => {
    const widget = board.widgets.get(widgetId);
    // INVARIANT: as with Details, a mark of a widget whose run the warehouse refused as busy opens no drilldown.
    if (!widget || busy.has(widget.id)) return;

    const drawn = answerOf(answer);
    const point =
      drawn && markPoint(widget.body, drawn, mark, range, widget.grain);
    setDrilldown({
      widget,
      open: true,
      mark: point ? { kind: "point", point } : { kind: "unread" },
    });
  };

  return (
    <>
      <Dashboard
        root={appRoot()}
        dashboardId={board.dashboardId}
        theme={theme}
        language={i18n.resolvedLanguage ?? "en"}
        texts={{
          dashboard: {
            loading: "Loading",
            cannotBeShown: "Couldn't load this dashboard.",
          },
          frame: {
            loading: "Loading",
            cannotBeShown: "This widget couldn't be loaded.",
            cannotBeShownFor: failureTexts(isAdmin),
            openLarger: (title) => `Expand ${title}`,
            close: t("common.actions.close"),
            retry: t("common.actions.retry"),
          },
        }}
        variables={range ? { range } : {}}
        overlayContainer={document.body}
        cellActions={(target) => [...details(target), ...more(target)]}
        onMarkPick={openMark}
      />
      {widgetMenu.menu}
      {drilldown ? (
        <WidgetDrilldown
          dashboard={id}
          widgetId={drilldown.widget.id}
          widget={drilldown.widget.body}
          name={drilldown.widget.name}
          label={drilldown.widget.body.title ?? drilldown.widget.name}
          open={drilldown.open}
          onOpenChange={(open) => setDrilldown({ ...drilldown, open })}
          {...drilldownRows(id, drilldown.widget, range)}
          mark={drilldown.mark}
        />
      ) : null}
    </>
  );
}
