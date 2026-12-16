import { ChevronRight } from "lucide-react";
import {
  useId,
  useState,
  type MouseEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";

import type { ConnectorHealth } from "@/api/connector-health-client";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  Badge,
  Button,
  Collapsible,
  CollapsibleContent,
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
import { ConnectorRunState, RunningSyncIndicator } from "./connector-run-state";
import { TONE_BADGE } from "./connector-health-tone";
import { ConnectorScheduleRequestChip } from "@/components/portal/connector-schedule-request-chip";
import {
  UNMEASURED,
  describeConnector,
  describeDuration,
  describeNextRun,
  describeRecording,
  describeSchedule,
  formatRecords,
  instanceKey,
  panelIdFor,
} from "@/lib/portal/connector-health";
import { useConnectorHealth } from "@/queries/connector-health";
import { rowActivation } from "@/lib/identities/row-activation";
import { cn } from "@/lib/utils";

const BASE_COLUMNS = 7;

export function ConnectorHealthPane({ children }: { children?: ReactNode }) {
  const { t } = useTranslation();
  const { data, isPending, isError, refetch } = useConnectorHealth();
  const [expanded, setExpanded] = useState<string | null>(null);

  if (isPending)
    return (
      <CenteredSpinner
        data-testid="page-manage-connector-health"
        className="min-h-[60vh]"
      />
    );
  if (isError || data === undefined) {
    return (
      <div
        data-testid="page-manage-connector-health"
        className="mx-auto w-full max-w-md p-8"
      >
        <ComingSoon variant="card" state="error" onRetry={() => refetch()} />
      </div>
    );
  }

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

      {children}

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
        <div className="rounded-lg border p-6 text-sm text-muted-foreground">
          {recording.state === "never_read"
            ? t("connectors.empty_never_read")
            : t("connectors.empty_recorded")}
        </div>
      ) : (
        <div className="max-w-full min-w-0 overflow-x-auto rounded-lg border">
          <Table containerClassName="@container">
            <TableHeader>
              <TableRow className={syncActions ? "[&>th]:px-3!" : undefined}>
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
                {syncActions && (
                  <TableHead className="w-32 min-w-32 text-right">{t("connectors.actions.column")}</TableHead>
                )}
              </TableRow>
            </TableHeader>
            <TableBody>
              {connectors.map((row) => {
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
                    data-state-name={state.state}
                    data-state={open ? "selected" : undefined}
                    aria-expanded={open}
                    aria-controls={panelId}
                    {...rowActivation(toggle)}
                    className={cn(
                      "cursor-pointer select-text",
                      syncActions && "[&>td]:px-3!"
                    )}
                  >
                    <TableCell>
                      <span className="inline-flex items-center gap-1.5">
                        <ChevronRight
                          aria-hidden="true"
                          className={cn(
                            "size-3.5 shrink-0 transition-transform duration-350 motion-reduce:transition-none",
                            open && "rotate-90"
                          )}
                        />
                        {row.connector}
                      </span>
                    </TableCell>
                    <TableCell>{row.source_id || UNMEASURED}</TableCell>
                    <ScheduleCell row={row} />
                    <TableCell>
                      {showRun ? (
                        <ConnectorRunState run={run} asOf={data.as_of} />
                      ) : (
                        <Badge
                          variant={TONE_BADGE[state.tone]}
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
                    {syncActions && (
                      <TableCell className="w-32 min-w-32 text-right" onClick={(event) => event.stopPropagation()}>
                        <ConnectorSyncAction row={row} run={run} />
                      </TableCell>
                    )}
                  </TableRow>,
                  <Collapsible
                    key={`syncs-${key}`}
                    open={open}
                    render={<TableRow aria-hidden={!open} />}
                    className="hidden has-[[data-slot=connector-details]:not([hidden])]:table-row"
                  >
                    <TableCell
                      colSpan={BASE_COLUMNS + Number(syncActions)}
                      id={panelId}
                      className="h-auto! border-b-0! py-0! whitespace-normal"
                    >
                      <CollapsibleContent
                        data-slot="connector-details"
                        inert={!open}
                        className="min-w-0 overflow-clip! [contain:inline-size] motion-safe:transition-[height,opacity] motion-safe:duration-350 motion-safe:ease-out motion-safe:data-[ending-style]:opacity-0 motion-safe:data-[starting-style]:opacity-0"
                      >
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
    </div>
  );
}

function ScheduleCell({ row }: { row: ConnectorHealth }) {
  const request = row.schedule_request;
  const schedule =
    request?.last_observation?.status === "applied" && request.crons.length
      ? {
          crons: request.crons,
          timezone: "UTC",
          suspended: row.schedule?.suspended ?? false,
        }
      : row.schedule;
  const tooltipId = useId();
  const nextRun =
    schedule == null ? null : describeNextRun(schedule, new Date());

  return (
    <TableCell className="align-middle">
      <div
        data-slot="schedule-next"
        className="flex items-center gap-1.5 leading-5 whitespace-nowrap"
      >
        {schedule == null ? (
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
