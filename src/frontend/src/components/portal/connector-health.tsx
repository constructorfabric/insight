import {
  ChevronRight,
  CornerDownRight,
  Info,
  Plus,
  TriangleAlert,
} from "lucide-react";
import {
  useId,
  useRef,
  useState,
  type MouseEvent,
  type KeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";

import type { ConnectorHealth } from "@/api/connector-health-client";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  Alert,
  AlertAction,
  AlertDescription,
  Badge,
  Button,
  Collapsible,
  CollapsibleContent,
  Empty,
  EmptyActions,
  EmptyDescription,
  EmptyHeader,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@gears-frontx/ui-kit";
import {
  ConnectorDialogs,
  type ConnectorDialog,
} from "@/components/portal/connector-instances";
import { ConnectorRowMenu } from "@/components/portal/connector-instances/row-menu";
import { ConnectorSchedulePane } from "@/components/portal/connector-schedule-pane";
import {
  describeRun,
  isActiveRun,
  projectRun,
  runDuration,
} from "@/lib/portal/connector-runs";
import { ConnectorSyncHistory } from "./connector-sync-history";
import { ConnectorSyncAction } from "./connector-sync-action";
import { ConnectorTimestamp } from "./connector-timestamp";
import {
  ConnectorRunState,
  RunningSyncIndicator,
  RunTooltip,
} from "./connector-run-state";
import { TONE_BADGE } from "./connector-health-tone";
import { ConnectorScheduleRequestChip } from "@/components/portal/connector-schedule-request-chip";
import {
  UNMEASURED,
  connectionFailure,
  describeConnector,
  describeDuration,
  describeNextRun,
  describeRecording,
  describeSchedule,
  formatRecords,
  instanceKey,
  isConnectionConfirmed,
  isPaused,
  panelIdFor,
} from "@/lib/portal/connector-health";
import {
  isEditable,
  mainRow,
  rowId,
  rowName,
} from "@/lib/portal/connector-rows";
import { useConnectorHealth } from "@/queries/connector-health";
import { rowActivation } from "@/lib/identities/row-activation";
import { cn } from "@/lib/utils";

const COLUMNS = 8;

export function ConnectorHealthPane() {
  const { t } = useTranslation();
  const { data, isError, isPending, refetch } = useConnectorHealth();
  const [expanded, setExpanded] = useState<string | null>(null);
  const [dialog, setDialog] = useState<ConnectorDialog>({ kind: "closed" });
  const addButton = useRef<HTMLButtonElement>(null);

  if (isPending)
    return (
      <CenteredSpinner
        data-testid="page-manage-connector-health"
        className="min-h-[60vh]"
      />
    );
  if (data === undefined) {
    return (
      <div
        data-testid="page-manage-connector-health"
        className="mx-auto w-full max-w-md p-8"
      >
        <ComingSoon variant="card" state="error" onRetry={() => refetch()} />
      </div>
    );
  }

  const add = (
    <Button
      ref={addButton}
      icon={<Plus />}
      onClick={() => setDialog({ kind: "pick" })}
    >
      {t("connectors.manage.add")}
    </Button>
  );
  const syncActions = data.sync_actions_available === true;
  const connectors = data.connectors;
  const recording = describeRecording(data);
  const polling = connectors.some(
    (row) => row.schedule_request?.last_observation?.status === "pending"
  );

  return (
    <div
      data-testid="page-manage-connector-health"
      className="mx-auto flex w-full max-w-[121rem] min-w-0 flex-col gap-3 p-4 md:p-6"
    >
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">
            {t("connectors.title")}
          </h1>
          <div
            role="status"
            aria-live="polite"
            className={cn(
              "text-sm",
              recording.state === "stopped" || recording.state === "unreadable"
                ? "text-destructive"
                : "text-muted-foreground"
            )}
          >
            <p>{recording.label}</p>
            {recording.detail !== "" && <p>{recording.detail}</p>}
          </div>
        </div>
        {connectors.length > 0 && add}
      </div>

      {isError && (
        <Alert>
          <TriangleAlert />
          <AlertDescription>
            {t("connectors.manage.refresh_failed")}
          </AlertDescription>
          <AlertAction>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => refetch()}
            >
              {t("common.actions.retry")}
            </Button>
          </AlertAction>
        </Alert>
      )}
      {data.schedule_read_error && (
        <p role="alert" className="text-sm text-warning">
          {data.schedule_read_error}
        </p>
      )}
      {data.history_read_error && (
        <p role="alert" className="text-sm text-warning">
          {data.history_read_error}
        </p>
      )}
      {connectors.length === 0 ? (
        <Empty>
          <EmptyHeader>
            <EmptyDescription>{t("connectors.manage.empty")}</EmptyDescription>
          </EmptyHeader>
          <EmptyActions>{add}</EmptyActions>
        </Empty>
      ) : (
        <div className="max-w-full min-w-0 overflow-x-auto rounded-lg border">
          <Table
            containerClassName="@container"
            className="[--table-pinned-fill:var(--background)]"
          >
            <TableHeader>
              <TableRow className="[&>th]:px-3!">
                <TableHead className="whitespace-normal">
                  {t("connectors.connector")}
                </TableHead>
                <TableHead className="whitespace-normal">
                  {t("connectors.instance")}
                </TableHead>
                <TableHead className="whitespace-normal">
                  {t("connectors.next_sync")}
                </TableHead>
                <TableHead className="whitespace-normal">
                  {t("connectors.state")}
                </TableHead>
                <TableHead className="whitespace-normal">
                  {t("connectors.last_sync_started")}
                </TableHead>
                <TableHead className="text-right whitespace-normal">
                  {t("connectors.duration")}
                </TableHead>
                <TableHead className="text-right whitespace-normal">
                  {t("connectors.records_reported")}
                </TableHead>
                <TableHead
                  pinned
                  style={{ insetInlineEnd: 0 }}
                  className="w-24 min-w-24 text-right"
                >
                  {t("connectors.actions.column")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {connectors.flatMap((row) => {
                const run = row.latest_run && projectRun(row.latest_run);
                const showRun =
                  run &&
                  (row.configured ||
                    isActiveRun(run) ||
                    data.checked_at == null ||
                    Date.parse(run.started_at) > Date.parse(data.checked_at));
                const state = showRun
                  ? describeRun(run.status)
                  : describeConnector(row);
                const latest = run ?? row.last_sync;
                const key = instanceKey(row);
                const open = expanded === key;
                const panelId = panelIdFor(row);
                const muted = !isConnectionConfirmed(row.condition);
                const failure = row.included_with
                  ? null
                  : connectionFailure(row.condition);
                const edit = () => {
                  if (isEditable(row)) setDialog({ kind: "edit", row });
                };
                const toggle = (
                  event:
                    | MouseEvent<HTMLTableRowElement>
                    | KeyboardEvent<HTMLTableRowElement>
                ) => {
                  setExpanded(open ? null : key);
                  const trigger = event.currentTarget.cells[0];
                  if (
                    !open &&
                    window.matchMedia?.(
                      "(max-width: 639px), (max-height: 839px)"
                    ).matches
                  )
                    requestAnimationFrame(() =>
                      trigger?.scrollIntoView?.({
                        block: "start",
                        inline: "nearest",
                      })
                    );
                };
                return [
                  <TableRow
                    key={key}
                    id={rowId(row)}
                    data-state-name={state.state}
                    data-state={open ? "selected" : undefined}
                    aria-expanded={open}
                    aria-controls={panelId}
                    {...rowActivation(toggle)}
                    className="cursor-pointer select-text [&>td]:px-3!"
                  >
                    <TableCell>
                      <span
                        className={cn(
                          "inline-flex items-center gap-1.5",
                          row.included_with && "ps-5"
                        )}
                      >
                        {row.included_with && (
                          <CornerDownRight
                            aria-hidden="true"
                            className="size-3.5 shrink-0 text-muted-foreground"
                          />
                        )}
                        <ChevronRight
                          aria-hidden="true"
                          className={cn(
                            "size-3.5 shrink-0 transition-transform duration-350 motion-reduce:transition-none",
                            open && "rotate-90"
                          )}
                        />
                        {row.title}
                      </span>
                    </TableCell>
                    <TableCell>
                      <InstanceName
                        row={row}
                        mainTitle={mainRow(connectors, row)?.title}
                      />
                    </TableCell>
                    <ScheduleCell row={row} />
                    <TableCell>
                      {showRun ? (
                        <ConnectorRunState
                          run={run}
                          asOf={data.as_of}
                          chipOnly
                          muted={muted}
                        />
                      ) : (
                        <Badge
                          variant={muted ? "secondary" : TONE_BADGE[state.tone]}
                          data-tone={state.tone}
                        >
                          {state.state === "syncing" && (
                            <RunningSyncIndicator />
                          )}
                          {state.label}
                        </Badge>
                      )}
                    </TableCell>
                    <TableCell className="tabular-nums">
                      <ConnectorTimestamp value={latest?.started_at} />
                    </TableCell>
                    {run ? (
                      <TableCell className="text-right tabular-nums">
                        {runDuration(run, data.as_of)}
                      </TableCell>
                    ) : (
                      <DurationCell sync={row.last_sync} asOf={data.as_of} />
                    )}
                    <TableCell className="text-right tabular-nums">
                      {formatRecords(latest?.records_reported ?? null)}
                    </TableCell>
                    <TableCell
                      pinned
                      style={{ insetInlineEnd: 0 }}
                      className="w-24 min-w-24 text-right"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <div className="flex items-center justify-end gap-1">
                        {syncActions && (
                          <ConnectorSyncAction
                            row={row}
                            run={run}
                            onEdit={edit}
                          />
                        )}
                        <ConnectorRowMenu
                          row={row}
                          onEdit={edit}
                          onRemove={() => {
                            if (isEditable(row))
                              setDialog({ kind: "remove", row });
                          }}
                        />
                      </div>
                    </TableCell>
                  </TableRow>,
                  <Collapsible
                    key={`syncs-${key}`}
                    open={open}
                    render={<TableRow aria-hidden={!open} />}
                    className="hidden has-[[data-slot=connector-details]:not([hidden])]:table-row"
                  >
                    <TableCell
                      colSpan={COLUMNS}
                      id={panelId}
                      className="h-auto! border-b-0! py-0! whitespace-normal"
                    >
                      <CollapsibleContent
                        data-slot="connector-details"
                        inert={!open}
                        className="min-w-0 overflow-clip! [contain:inline-size] motion-safe:transition-[height,opacity] motion-safe:duration-350 motion-safe:ease-out motion-safe:data-[ending-style]:opacity-0 motion-safe:data-[starting-style]:opacity-0"
                      >
                        {failure && (
                          <Alert
                            variant="destructive"
                            className="sticky left-4 mt-2 w-[calc(100cqw-2rem)]"
                          >
                            <TriangleAlert />
                            <AlertDescription>{failure}</AlertDescription>
                            {isEditable(row) && (
                              <AlertAction>
                                <Button
                                  type="button"
                                  size="sm"
                                  variant="outline"
                                  onClick={edit}
                                >
                                  {t("common.actions.edit")}
                                </Button>
                              </AlertAction>
                            )}
                          </Alert>
                        )}
                        <ConnectorSyncHistory
                          instance={row}
                          asOf={data.as_of}
                          schedule={
                            row.configured ? (
                              <ConnectorSchedulePane
                                row={row}
                                polling={polling}
                                reconcileIntervalSecs={
                                  data.typical_read_interval_ms == null
                                    ? null
                                    : data.typical_read_interval_ms / 1000
                                }
                              />
                            ) : undefined
                          }
                        />
                      </CollapsibleContent>
                    </TableCell>
                  </Collapsible>,
                ];
              })}
            </TableBody>
          </Table>
        </div>
      )}
      <ConnectorDialogs
        dialog={dialog}
        rows={connectors}
        addButton={addButton}
        onChange={setDialog}
        onRefresh={refetch}
      />
    </div>
  );
}

function InstanceName({
  row,
  mainTitle,
}: {
  row: ConnectorHealth;
  mainTitle: string | undefined;
}) {
  const { t } = useTranslation();
  const note = row.included_with
    ? t("connectors.manage.included_with", {
        name: mainTitle ?? row.included_with,
      })
    : row.read_only
      ? t("connectors.manage.operator_managed")
      : null;

  return (
    <div className="flex flex-col items-start">
      <span>{rowName(row) || UNMEASURED}</span>
      {note && <span className="text-xs text-muted-foreground">{note}</span>}
      {!row.included_with && <ConnectionLine condition={row.condition} />}
    </div>
  );
}

function ConnectionLine({ condition }: Pick<ConnectorHealth, "condition">) {
  const { t } = useTranslation();
  const connection = condition?.connection;
  if (connection?.state === "checking")
    return (
      <span className="text-xs text-muted-foreground">
        {t("connectors.connection.checking")}
      </span>
    );
  if (connection?.state !== "failed") return null;

  return (
    <RunTooltip lines={[connection.reason]}>
      <span className="inline-flex items-center gap-1 text-xs text-destructive">
        {connection.part
          ? t("connectors.connection.part_failed", { part: connection.part })
          : t("connectors.connection.failed")}
        <Info aria-hidden="true" className="size-3 shrink-0" />
      </span>
    </RunTooltip>
  );
}

function ScheduleCell({ row }: { row: ConnectorHealth }) {
  const request = row.schedule_request;
  const suspended = isPaused(row.condition, row.schedule);
  const schedule =
    request?.last_observation?.status === "applied" && request.crons.length
      ? {
          crons: request.crons,
          timezone: "UTC",
          suspended,
        }
      : row.schedule && { ...row.schedule, suspended };
  const tooltipId = useId();
  const planned = suspended || isConnectionConfirmed(row.condition);
  const nextRun =
    schedule == null ? null : describeNextRun(schedule, new Date());

  return (
    <TableCell className="align-middle">
      <div
        data-slot="schedule-next"
        className="flex items-center gap-1.5 leading-5 whitespace-nowrap"
      >
        {schedule == null || !planned ? (
          UNMEASURED
        ) : (
          <Tooltip>
            <TooltipTrigger
              aria-describedby={tooltipId}
              render={
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-auto cursor-help p-0 text-left font-normal"
                />
              }
            >
              {nextRun?.text}
            </TooltipTrigger>
            <TooltipContent id={tooltipId} role="tooltip">
              <div className="flex flex-col">
                {schedule.crons.map((cron, index) => (
                  <span key={index} className="block font-mono">
                    {cron}
                  </span>
                ))}
                <span className="block text-muted-foreground">
                  {describeSchedule(schedule)}
                </span>
                {nextRun?.detail != null && (
                  <span className="block">{nextRun.detail}</span>
                )}
              </div>
            </TooltipContent>
          </Tooltip>
        )}
        <ConnectorScheduleRequestChip row={row} />
      </div>
    </TableCell>
  );
}

function DurationCell({
  sync,
  asOf,
}: {
  sync: ConnectorHealth["last_sync"];
  asOf: string;
}) {
  const duration = describeDuration(sync, asOf);
  return (
    <TableCell className="text-right tabular-nums">{duration.text}</TableCell>
  );
}
