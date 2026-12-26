import {
  useEffect,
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
  type DashboardHost,
  type FailureReport,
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
import {
  dashboardPathSearch,
  useDashboardTableUrl,
} from "@/lib/custom/dashboard-table-url";
import type { PortalSearchPatch } from "@/lib/portal/portal-search";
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

type Shown = Drawn & { id: string; key: string };

const NO_BOARD: Shown = {
  id: "",
  key: "",
  dashboardId: "",
  file: { types: [], instances: [] },
  runs: new Map(),
  widgets: new Map(),
  places: new Map(),
};

interface Boards {
  served: Shown;
  // INVARIANT: a Dashboard of another id loads from the older file and fails.
  loaded: Shown;
  // INVARIANT: each failure is a new object. A board compares objects to ignore a failure from before its mount.
  failed: { key: string } | undefined;
}

let boards: Boards = {
  served: NO_BOARD,
  loaded: NO_BOARD,
  failed: undefined,
};
const boardListeners = new Set<() => void>();

function setBoards(change: Partial<Boards>): void {
  boards = { ...boards, ...change };
  for (const listener of boardListeners) listener();
}

function subscribeBoards(onChange: () => void): () => void {
  boardListeners.add(onChange);
  return () => boardListeners.delete(onChange);
}

// INVARIANT: FrontX hands a pick the answer object this host returned, so a lookup by identity proves its shape.
const answers = new WeakMap<object, FrontxAnswer>();

const answerOf = (value: unknown): FrontxAnswer | undefined =>
  typeof value === "object" && value !== null ? answers.get(value) : undefined;

const host: DashboardHost = {
  loadFile: async (signal) => {
    const { file } = boards.served;
    return [
      file,
      ...(await loadWidgetParts(WIDGET_LIST, signal, location.href)),
    ];
  },
  request: async ({ path, body }) => {
    const run = boards.served.runs.get(path);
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

// SAFETY: the report leaves out the message. It can quote answer values and host error text, and FrontX writes it to the console.
function reportFailure(report: FailureReport): void {
  const { served } = boards;
  const current = report.dashboardId === served.dashboardId;
  const cell = report.scope === "cell" ? report : undefined;
  // WORKAROUND: Sentry drops an event with the same message and fingerprint as the event before it, so the message names the cell or the dashboard.
  Sentry.captureMessage(
    cell
      ? `A FrontX dashboard cell failed: ${cell.widgetId}`
      : `A FrontX dashboard failed: ${report.dashboardId}`,
    {
      level: "error",
      fingerprint: [`frontx-${report.scope}-failure`, report.kind],
      tags: {
        "frontx.failure_kind": report.kind,
        "frontx.role": cell?.role,
        "frontx.widget_type": cell?.widgetType,
        "insight.dashboard_id": current ? served.id : undefined,
        "insight.widget_id":
          current && cell ? served.widgets.get(cell.widgetId)?.id : undefined,
      },
    }
  );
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

const DASHBOARD_FAILED = "Couldn't load this dashboard.";

const DRAW_FAILED = "Couldn't draw this widget.";

const RUN_FAILED = "The metric could not be run.";

function failureTexts(admin: boolean): FrameTexts["cannotBeShownFor"] {
  return {
    ...(admin ? { request: RUN_FAILED, request_refused: RUN_FAILED } : {}),
    transform: DRAW_FAILED,
    data: DRAW_FAILED,
    render_widget: DRAW_FAILED,
  };
}

let root: DashboardRoot | undefined;

const appRoot = () => (root ??= new DashboardRoot({ host, keepDrawing: true }));

function refreshTo(board: Shown): void {
  setBoards({ served: board, failed: undefined });
  void appRoot()
    .refresh()
    .then((outcome) => {
      if (boards.served !== board) return;
      if (outcome.ok) {
        setBoards({ loaded: board, failed: undefined });
        return;
      }

      reportFailure({
        scope: "dashboard",
        kind: "file",
        dashboardId: board.dashboardId,
        message: outcome.problem,
      });
      setBoards({ served: boards.loaded, failed: { key: board.key } });
    });
}

let viewedId = "";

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
  path?: string;
  search?: Record<string, unknown>;
  setSearch?: (patch: PortalSearchPatch, opts?: { replace?: boolean }) => void;
}

export default function FrontxBoard({
  id,
  read,
  range,
  path,
  search,
  setSearch,
}: FrontxBoardProps) {
  const { t, i18n } = useTranslation();
  const { isAdmin } = useIsAdmin();
  const widgets = useQuery(dashboardWidgetsQuery(id));
  const [boardHost, setBoardHost] = useState<HTMLDivElement | null>(null);
  const fallback = dashboardPathSearch();
  useDashboardTableUrl(
    boardHost,
    widgets.data ?? [],
    path ?? fallback.path,
    search ?? fallback.search,
    setSearch ?? (() => undefined),
  );
  const theme = useAppliedTheme();
  const [drilldown, setDrilldown] = useState<{
    widget: DashboardWidget;
    open: boolean;
    mark?: ClickedMark;
  }>();
  const editable = dashboardAllows(read.access).edit;
  const widgetMenu = useWidgetMenu(id, read);
  const { loaded, failed } = useSyncExternalStore(
    subscribeBoards,
    () => boards
  );
  // INVARIANT: a failure from before this mount is stale. The mount refreshes the board again or draws the loaded board.
  const [failedBeforeMount] = useState(() => boards.failed);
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

  // INVARIANT: a layout effect, so the served file changes before the dashboard's own effect reads it. The root reads the first file at its first load.
  useLayoutEffect(() => {
    if (!board || board.key === boards.served.key) return;
    if (boards.served.key === "") {
      setBoards({ served: board, loaded: board });
      return;
    }
    refreshTo(board);
  }, [board]);

  const dashboardId = board?.dashboardId;
  // INVARIANT: a passive effect, so the cells of the board before leave first and the release unregisters their extensions.
  useEffect(() => {
    if (dashboardId === undefined || dashboardId === viewedId) return;
    if (viewedId !== "") void appRoot().release(viewedId);
    viewedId = dashboardId;
  }, [dashboardId]);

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
  if (board && failed !== failedBeforeMount && failed?.key === board.key) {
    return (
      <ComingSoon
        variant="card"
        state="error"
        label={DASHBOARD_FAILED}
        onRetry={() => refreshTo(board)}
      />
    );
  }
  if (!board || board.dashboardId !== loaded.dashboardId)
    return <CenteredSpinner className="min-h-40" />;

  const details = ({ widgetId }: CellActionTarget): CellAction[] => {
    const widget = board.widgets.get(widgetId);
    // INVARIANT: the drilldown sends no query to a warehouse that refused this widget's run as busy, and reads nothing for a metric with no records of its own.
    if (!widget || busy.has(widget.id) || widget.records === false) return [];

    return [
      {
        id: "details",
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
      <div ref={setBoardHost}>
      <Dashboard
        root={appRoot()}
        dashboardId={board.dashboardId}
        theme={theme}
        language={i18n.resolvedLanguage ?? "en"}
        texts={{
          dashboard: {
            loading: "Loading",
            cannotBeShown: DASHBOARD_FAILED,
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
        onFailure={reportFailure}
        cellActions={(target) => [...details(target), ...more(target)]}
        onMarkPick={openMark}
      />
      </div>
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
