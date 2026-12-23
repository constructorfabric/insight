import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { useEffect, useId, useRef, useState, type RefObject } from "react";

import { ConnectorsApiError } from "@/api/connectors-client";
import type { ScheduleRead } from "@/api/connector-health-client";
import { CronRows } from "./crons";
import { MinuteField } from "./minute";
import { TimeSelect } from "./time";
import { ConnectorScheduleRuns } from "../connector-schedule-runs";
import { rowIndex, violations, type Violation } from "./refusals";
import { saveError } from "./save-error";

import { ConnectorScheduleTooltip } from "../connector-schedule-tooltip";
import { resetScheduleTooltip } from "@/lib/portal/connector-schedule-tooltip";
import { scheduleClockPhrase } from "@/lib/portal/connector-schedule-time";
import { validateScheduleCrons } from "@/lib/portal/connector-schedule-validation";
import {
  isScheduleOverride,
  savedSchedule,
} from "@/lib/portal/connector-schedule";
import { useConnectorScheduleAuthor } from "@/queries/connector-schedule-author";
import { useHeightTransition } from "@/hooks/use-height-transition";
import {
  Alert,
  Button,
  Select,
  SelectTrigger,
  SelectValue,
  SelectContent,
  SelectItem,
} from "@gears-frontx/ui-kit";
import {
  HOUR_CHOICES,
  choiceCrons,
  detectChoice,
  type ScheduleChoice,
} from "@/lib/portal/connector-schedule-editor";

interface Props {
  read: ScheduleRead;
  changeable: boolean;
  saving: boolean;
  syncs: boolean;
  runsControl: RefObject<HTMLButtonElement | null>;
  save: (etag: string, crons: string[] | null) => Promise<ScheduleRead>;
  reload: () => Promise<ScheduleRead>;
  onSettled: () => void;
}

interface Draft {
  base: ScheduleRead;
  choice: ScheduleChoice;
}

function presetOptions() {
  return [
    ...HOUR_CHOICES.map((hours) => ({
      value: `hours-${hours}`,
      label: i18n.t("connectors.editor.every_hours", { count: hours }),
    })),
    { value: "daily", label: i18n.t("connectors.editor.every_day") },
    { value: "weekdays", label: i18n.t("connectors.editor.every_weekday") },
    { value: "custom", label: i18n.t("connectors.editor.custom_cron") },
  ];
}

const sameValue = (left: unknown, right: unknown) =>
  JSON.stringify(left) === JSON.stringify(right);

export function ConnectorScheduleEditor({
  read,
  changeable,
  saving,
  syncs,
  runsControl,
  save,
  reload,
  onSettled,
}: Props) {
  const { t } = useTranslation();
  const options = presetOptions();
  const id = useId();
  const [draft, setDraft] = useState<Draft | null>(null);
  const [discarded, setDiscarded] = useState(0);
  const [error, setError] = useState<string | { conflict: ScheduleRead }>("");
  const [fieldErrors, setFieldErrors] = useState<Violation[]>([]);
  const [busy, setBusy] = useState(false);
  const [validationAttempt, setValidationAttempt] = useState(0);

  const base = draft?.base ?? read;
  const saved = savedSchedule(base.schedule);
  const savedChoice = saved && detectChoice(saved.crons);
  const choice = draft?.choice ?? savedChoice;
  const value =
    choice?.kind === "hours" ? `hours-${choice.hours}` : (choice?.kind ?? null);
  const time = choice && choice.kind !== "custom" ? choice.time : null;
  const [form, capturePresetHeight] = useHeightTransition<HTMLFormElement>(
    value ?? undefined
  );
  const focusRefusal = useRef(false);
  useEffect(() => {
    if (busy || !focusRefusal.current) return;
    focusRefusal.current = false;
    const target = form.current?.querySelector<HTMLElement>(
      'input[aria-invalid="true"], [data-refusal]'
    );
    target?.focus();
  }, [busy, error, fieldErrors, form]);

  const crons = choice ? choiceCrons(choice) : [];
  const clientErrors =
    choice?.kind === "custom" ? validateScheduleCrons(crons) : [];
  const canBuild = crons.length > 0 && clientErrors.length === 0;
  const errors = [...clientErrors, ...fieldErrors];
  const changed =
    draft !== null &&
    !sameValue(
      choiceCrons(detectChoice(crons)),
      savedChoice && choiceCrons(savedChoice)
    );
  const alerts = errors.filter((violation) => {
    const index = rowIndex(violation);
    return choice?.kind !== "custom" || index === null || index >= crons.length;
  });
  const preset = options.find((option) => option.value === value);
  const locked = !changeable || saving || busy;
  const fieldsKey = `${discarded}/${saved?.crons.join(";")}`;

  const live = read.schedule.live;
  const settled =
    read.schedule.status !== "pending" && read.schedule.status !== null;
  const upcoming = draft
    ? canBuild && { crons, timezone: "UTC" }
    : settled &&
      live?.timezone &&
      !live.suspended && { crons: live.crons, timezone: live.timezone };

  const conflict =
    typeof error === "string" ? null : error.conflict.schedule.requested;
  const person = useConnectorScheduleAuthor(conflict?.updated_by);
  const author =
    person === t("connectors.schedule.you")
      ? t("connectors.schedule.you_subject")
      : person === t("connectors.schedule.another_admin")
        ? t("connectors.schedule.another_admin_subject")
        : person;
  const message =
    typeof error === "string"
      ? error
      : t(
          person === t("connectors.schedule.you")
            ? "connectors.editor.conflict_self"
            : "connectors.editor.conflict_other",
          { author, time: scheduleClockPhrase(conflict?.updated_at) }
        );

  function change(next: ScheduleChoice) {
    setDraft(sameValue(next, savedChoice) ? null : { base, choice: next });
    setFieldErrors([]);
  }

  function select(nextValue: string) {
    if (nextValue !== value) capturePresetHeight();
    if (nextValue === "custom") {
      change({ kind: "custom", crons: crons.length ? crons : [""] });
    } else if (nextValue === "daily" || nextValue === "weekdays") {
      change({ kind: nextValue, time: time ?? "09:00" });
    } else {
      change({
        kind: "hours",
        hours: Number(nextValue.slice(6)),
        time: time ?? "00:00",
      });
    }
  }

  function discard() {
    setDraft(null);
    setDiscarded((count) => count + 1);
    setFieldErrors([]);
  }

  function cancel() {
    capturePresetHeight();
    discard();
    setError("");
    onSettled();
  }

  async function submit(reset: boolean) {
    if (!reset) setValidationAttempt((attempt) => attempt + 1);
    if (locked || (!reset && (!canBuild || !changed))) return;
    setBusy(true);
    setError("");
    setFieldErrors([]);
    try {
      await save(base.etag, reset ? null : crons);
      discard();
      onSettled();
    } catch (failure) {
      focusRefusal.current = true;
      if (failure instanceof ConnectorsApiError && failure.status === 412) {
        try {
          const next = await reload();
          discard();
          setError({ conflict: next });
        } catch {
          setError(t("connectors.editor.reload_error"));
        }
      } else if (
        failure instanceof ConnectorsApiError &&
        failure.status === 400
      ) {
        const descriptions = violations(failure);
        setFieldErrors(
          descriptions.length
            ? descriptions
            : [
                {
                  description: t("connectors.editor.validation_error"),
                },
              ]
        );
      } else if (failure instanceof ConnectorsApiError) {
        setError(saveError(failure, base.schedule.next_reconcile_at));
        await reload().catch(() => undefined);
        discard();
      } else {
        setError(t("connectors.editor.save_error"));
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      ref={form}
      data-slot="connector-schedule-editor"
      className="grid max-w-lg min-w-0 grid-cols-1 gap-3 [overflow-wrap:anywhere] whitespace-normal"
      onSubmit={(event) => {
        event.preventDefault();
        void submit(false);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && draft && !busy) {
          event.preventDefault();
          cancel();
        }
      }}
    >
      {message && (
        <Alert role="alert" data-refusal tabIndex={-1} variant="destructive">
          {message}
        </Alert>
      )}
      <fieldset
        disabled={locked}
        aria-label={t("connectors.schedule.heading")}
        className="min-w-0 space-y-3"
      >
        <div className="min-w-0 space-y-1.5">
          <label
            htmlFor={`${id}-runs`}
            className="block text-xs font-medium text-muted-foreground"
          >
            {t("connectors.editor.runs")}
          </label>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <div className="w-[220px] max-w-full min-w-0">
              <Select
                value={value}
                disabled={locked}
                onValueChange={(next) => {
                  if (typeof next === "string") select(next);
                }}
              >
                <SelectTrigger
                  id={`${id}-runs`}
                  ref={runsControl}
                  size="sm"
                  className="w-full min-w-0"
                >
                  <SelectValue>
                    {preset?.label ?? t("connectors.schedule.default_schedule")}
                  </SelectValue>
                </SelectTrigger>
                <SelectContent align="start">
                  {options.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            {choice && (
              <div className="contents text-sm text-muted-foreground">
                {choice.kind !== "custom" && (
                  <div className="flex max-w-full min-w-0 items-center gap-2">
                    <span>
                      {choice.kind === "hours"
                        ? choice.hours === 1
                          ? t("connectors.editor.at_minute")
                          : t("connectors.editor.starting")
                        : t("connectors.editor.at")}
                    </span>
                    {choice.kind === "hours" && choice.hours === 1 ? (
                      <MinuteField
                        key={fieldsKey}
                        value={choice.time.slice(3)}
                        onChange={(minute) =>
                          change({
                            ...choice,
                            time: minute ? `00:${minute}` : "",
                          })
                        }
                      />
                    ) : (
                      <TimeSelect
                        label={
                          choice.kind === "hours"
                            ? t("connectors.editor.start_time")
                            : t("connectors.editor.time")
                        }
                        disabled={locked}
                        value={choice.time}
                        onChange={(time) => change({ ...choice, time })}
                      />
                    )}
                  </div>
                )}
                <span>
                  {draft
                    ? t("common.period.utc")
                    : (saved?.timezone ?? t("connectors.controller_time"))}
                </span>
              </div>
            )}
          </div>
          {saved && saved.crons.length > 1 && choice?.kind !== "custom" && (
            <p className="text-xs text-warning">
              {t("connectors.editor.replaces_expressions", {
                count: saved.crons.length,
              })}
            </p>
          )}
        </div>
        {choice?.kind === "custom" && (
          <CronRows
            key={fieldsKey}
            id={id}
            crons={choice.crons}
            clientErrors={clientErrors}
            errors={fieldErrors}
            validationAttempt={validationAttempt}
            onChange={(crons) => change({ kind: "custom", crons })}
          />
        )}
      </fieldset>
      {syncs && upcoming && <ConnectorScheduleRuns {...upcoming} />}
      {choice && choice.kind !== "custom" && !canBuild && (
        <p className="text-sm text-destructive">
          {t("connectors.editor.invalid_schedule")}
        </p>
      )}
      {alerts.length > 0 && (
        <Alert role="alert" data-refusal tabIndex={-1} variant="destructive">
          {alerts.map((violation, index) => (
            <p key={index}>{violation.description}</p>
          ))}
        </Alert>
      )}
      <div className="flex flex-wrap items-center gap-3 empty:hidden">
        {isScheduleOverride(base.schedule.requested) && changeable && (
          <ConnectorScheduleTooltip
            content={resetScheduleTooltip(
              base.schedule.inherited,
              base.schedule.next_reconcile_at
            )}
          >
            <Button
              type="button"
              variant="link"
              size="sm"
              className="max-w-full whitespace-normal"
              disabled={busy || saving}
              onClick={() => void submit(true)}
            >
              {t("connectors.editor.reset_default")}
            </Button>
          </ConnectorScheduleTooltip>
        )}
        {changed && (
          <div className="flex gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={cancel}
            >
              {t("common.actions.cancel")}
            </Button>
            <Button
              type="submit"
              size="sm"
              loading={busy}
              disabled={!changeable || saving || !canBuild}
            >
              {t("common.actions.save")}
            </Button>
          </div>
        )}
      </div>
    </form>
  );
}
