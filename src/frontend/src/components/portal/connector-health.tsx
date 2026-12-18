import { ChevronRight, Plus, TriangleAlert } from "lucide-react";
import {
  useId,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";

import type { ConnectorHealth } from "@/api/connector-health-client";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Collapsible,
  CollapsibleContent,
  Empty,
  EmptyContent,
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
import { ConnectorSchedulePane } from "@/components/portal/connector-schedule-pane";
import {
  ConnectorDialogs,
  type ConnectorDialog,
} from "@/components/portal/connector-instances";
import { ConnectorStatus } from "@/components/portal/connector-instances/connector-status";
import { ConnectorRowMenu } from "@/components/portal/connector-instances/row-menu";
import {
  describeRun,
  isActiveRun,
  projectRun,
} from "@/lib/portal/connector-runs";
import { ConnectorSyncHistory } from "./connector-sync-history";
import { ConnectorSyncAction } from "./connector-sync-action";
import { ConnectorTimestamp } from "./connector-timestamp";
import { ConnectorRunState, RunningSyncIndicator } from "./connector-run-state";
import { TONE_BADGE } from "./connector-health-tone";
import { ConnectorScheduleRequestChip } from "@/components/portal/connector-schedule-request-chip";
import {
  UNMEASURED,
  describeNextRun,
  describeRecording,
  describeSchedule,
  describeSync,
  instanceKey,
  panelIdFor,
} from "@/lib/portal/connector-health";
import { canEdit, type ConnectorRow } from "@/lib/portal/connector-rows";
import { useConnectorList } from "@/queries/connector-list";
import { rowActivation } from "@/lib/identities/row-activation";
import { cn } from "@/lib/utils";

const COLUMNS = 6;

export function ConnectorHealthPane() {
  const { t } = useTranslation();
  const {
    rows,
    summary: data,
    catalog,
    isPending,
    isError,
    retry,
  } = useConnectorList();
  const [expanded, setExpanded] = useState<string | null>(null);
  const [dialog, setDialog] = useState<ConnectorDialog>({ kind: "closed" });

  const entries = catalog.data ?? [];
  const add = (
    <Button
      icon={<Plus />}
      disabled={!catalog.isSuccess}
      onClick={() => setDialog({ kind: "pick" })}
    >
      {t("connectors.manage.add")}
    </Button>
  );
  const dialogs = (
    <ConnectorDialogs dialog={dialog} catalog={entries} onChange={setDialog} />
  );

  if (isPending)
    return (
      <PaneShell action={add} catalogFailed={catalog.isError}>
        <CenteredSpinner className="min-h-[40vh]" />
        {dialogs}
      </PaneShell>
    );
  if (isError || data === undefined || rows === undefined) {
    return (
      <PaneShell action={add} catalogFailed={catalog.isError}>
        <ComingSoon
          variant="card"
          state="error"
          label={t("connectors.load_failed")}
          onRetry={retry}
        />
        {dialogs}
      </PaneShell>
    );
  }

  const syncActions = data.sync_actions_available === true;
  const entryOf = (connector: string) =>
    entries.find((entry) => entry.name === connector);
  const recording = describeRecording(data);
  const polling = rows.some(
    (row) => row.schedule_request?.last_observation?.status === "pending"
  );

  return (
    <PaneShell
      action={rows.length > 0 && add}
      catalogFailed={catalog.isError}
      status={
        rows.length > 0 && (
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
        )
      }
    >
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
      {rows.length === 0 ? (
        <Empty className="max-w-none">
          <EmptyHeader>
            <EmptyDescription>{t("connectors.manage.empty")}</EmptyDescription>
          </EmptyHeader>
          <EmptyContent>{add}</EmptyContent>
        </Empty>
      ) : (
        <div className="max-w-full min-w-0 overflow-x-auto rounded-lg border">
          <Table
            containerClassName="@container"
            className="[--table-pinned-fill:var(--background)]"
          >
            <TableHeader>
              <TableRow className={syncActions ? "[&>th]:px-3!" : undefined}>
                <TableHead className="whitespace-normal">
                  {t("connectors.connector")}
                </TableHead>
                <TableHead className="w-full whitespace-normal">
                  {t("connectors.instance")}
                </TableHead>
                <TableHead className="min-w-20 whitespace-normal">
                  {t("connectors.next_sync")}
                </TableHead>
                <TableHead className="w-32 min-w-32 whitespace-normal">
                  {t("connectors.state")}
                </TableHead>
                <TableHead className="whitespace-normal @5xl:whitespace-nowrap">
                  {t("connectors.last_sync_started")}
                </TableHead>
                <TableHead
                  pinned
                  style={{ insetInlineEnd: 0 }}
                  className="w-32 min-w-32 text-right"
                >
                  {t("connectors.actions.column")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((row) => {
                const run = row.latest_run && projectRun(row.latest_run);
                const showRun =
                  run &&
                  (row.configured ||
                    isActiveRun(run) ||
                    data.checked_at == null ||
                    Date.parse(run.started_at) > Date.parse(data.checked_at));
                const state = showRun
                  ? describeRun(run.status)
                  : row.last_sync
                    ? describeSync(row.last_sync)
                    : null;
                const latest = run ?? row.last_sync;
                const entry = entryOf(row.connector);
                const edit = () => {
                  if (entry && row.instance)
                    setDialog({ kind: "form", entry, instance: row.instance });
                };
                const editInsteadOfSync =
                  row.status?.state === "failing" &&
                  row.actions?.includes("sync_now") !== true &&
                  !(run && isActiveRun(run)) &&
                  canEdit(row, entry);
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
                    data-state-name={state?.state}
                    data-state={open ? "selected" : undefined}
                    aria-expanded={open}
                    aria-controls={panelId}
                    {...rowActivation(toggle)}
                    className={cn(
                      "cursor-pointer select-text",
                      syncActions && "[&>td]:px-3!"
                    )}
                  >
                    <TableCell className="whitespace-normal @5xl:whitespace-nowrap">
                      <span className="inline-flex items-center gap-1.5">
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
                    <NameCell row={row} />
                    <ScheduleCell row={row} />
                    <TableCell className="whitespace-normal">
                      <ConnectorStatus status={row.status} clamped />
                    </TableCell>
                    <TableCell className="whitespace-normal tabular-nums @5xl:whitespace-nowrap">
                      <div className="flex flex-col items-start gap-1">
                        {showRun ? (
                          <ConnectorRunState run={run} asOf={data.as_of} />
                        ) : (
                          state && (
                            <Badge
                              variant={TONE_BADGE[state.tone]}
                              data-tone={state.tone}
                            >
                              {state.state === "syncing" && (
                                <RunningSyncIndicator />
                              )}
                              {state.label}
                            </Badge>
                          )
                        )}
                        <ConnectorTimestamp value={latest?.started_at} />
                      </div>
                    </TableCell>
                    <TableCell
                      pinned
                      style={{ insetInlineEnd: 0 }}
                      className="w-32 min-w-32 text-right"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <div className="flex items-center justify-end gap-1">
                        {editInsteadOfSync ? (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            className="w-24"
                            onClick={edit}
                          >
                            {t("common.actions.edit")}
                          </Button>
                        ) : (
                          syncActions && (
                            <ConnectorSyncAction row={row} run={run} />
                          )
                        )}
                        <ConnectorRowMenu
                          row={row}
                          entry={entry}
                          onEdit={edit}
                          onRemove={() => {
                            if (row.instance)
                              setDialog({
                                kind: "remove",
                                instance: row.instance,
                                title: row.title,
                              });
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
                        {row.status?.state === "failing" && (
                          <Alert variant="destructive" className="mt-3">
                            <TriangleAlert />
                            <AlertDescription>
                              {row.status.reason}
                            </AlertDescription>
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
      {dialogs}
    </PaneShell>
  );
}

function PaneShell({
  status,
  action,
  catalogFailed,
  children,
}: {
  status?: ReactNode;
  action: ReactNode;
  catalogFailed: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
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
          {status}
        </div>
        {action}
      </div>
      {catalogFailed && (
        <p role="alert" className="text-sm text-destructive">
          {t("connectors.manage.catalog_failed")}
        </p>
      )}
      {children}
    </div>
  );
}

function NameCell({ row }: { row: ConnectorRow }) {
  const { t } = useTranslation();
  const note = row.includedWith
    ? t("connectors.manage.included_with", { name: row.includedWith })
    : row.instance?.read_only
      ? t("connectors.manage.operator_managed")
      : null;

  return (
    <TableCell className="max-w-0 min-w-24">
      <div className="flex flex-col">
        <span
          className="line-clamp-2 break-words whitespace-normal"
          title={row.name}
        >
          {row.name || UNMEASURED}
        </span>
        {note && (
          <span
            className="line-clamp-2 text-xs whitespace-normal text-muted-foreground"
            title={
              row.instance?.read_only
                ? t("connectors.manage.operator_managed_detail")
                : undefined
            }
          >
            {note}
          </span>
        )}
      </div>
    </TableCell>
  );
}

function ScheduleCell({ row }: { row: ConnectorHealth }) {
  const request = row.schedule_request;
  const planned =
    request?.last_observation?.status === "applied" && request.crons.length
      ? {
          crons: request.crons,
          timezone: "UTC",
          suspended: row.schedule?.suspended ?? false,
        }
      : row.schedule;
  const schedule =
    planned?.suspended || row.status?.state === "paused" ? null : planned;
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
