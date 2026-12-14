import { useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { ShieldCheck } from "lucide-react";
import {
  Alert,
  AlertDescription,
  Button,
  DatePicker,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@gears-frontx/ui-kit";

import { ApiTokenShown } from "@/components/portal/api-token-shown";
import { formatDate } from "@/lib/format";
import {
  customDateBounds,
  customDateRange,
  fromInputDate,
  expiryAfter,
  lifetimeDays,
  LIFETIME_PRESET_DAYS,
  toInputDate,
  type LifetimeChoice,
} from "@/lib/portal/api-token-lifetime";
import { useCreateApiToken } from "@/queries/api-tokens";

const LABEL_MAX_CHARS = 255;
const CUSTOM = "custom";
const DATE_PATTERN = "d MMM yyyy";

function choiceOf(
  option: string | null,
  customDate: string
): LifetimeChoice | null {
  if (option === null) return null;
  if (option === CUSTOM) return { kind: "custom", date: customDate };
  const days = LIFETIME_PRESET_DAYS.find((preset) => String(preset) === option);
  return days === undefined ? null : { kind: "preset", days };
}

function optionLabelKey(option: string) {
  return option === CUSTOM
    ? "api_tokens.create.lifetime_custom"
    : `api_tokens.create.lifetime_${option}`;
}

export function ApiTokenCreateDialog({ onClose }: { onClose: () => void }) {
  const create = useCreateApiToken();
  const closable = !create.isPending && create.data === undefined;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && closable) onClose();
      }}
    >
      <DialogContent className="sm:max-w-xl" showCloseButton={closable}>
        {create.data ? (
          <ApiTokenShown created={create.data} onDone={onClose} />
        ) : (
          <CreateTokenForm create={create} onCancel={onClose} />
        )}
      </DialogContent>
    </Dialog>
  );
}

function CreateTokenForm({
  create,
  onCancel,
}: {
  create: ReturnType<typeof useCreateApiToken>;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  const [now] = useState(() => new Date());
  const [label, setLabel] = useState("");
  const [option, setOption] = useState<string | null>(null);
  const [customDate, setCustomDate] = useState("");

  const bounds = customDateBounds(now);
  const range = customDateRange(now);
  const choice = choiceOf(option, customDate);
  const days = choice === null ? null : lifetimeDays(choice, now);
  const trimmed = label.trim();
  const dateInvalid = option === CUSTOM && customDate !== "" && days === null;
  const ready = trimmed !== "" && days !== null && !create.isPending;

  const submit = () => {
    if (!ready) return;
    const lifetime = choice === null ? null : lifetimeDays(choice, new Date());
    if (lifetime === null) return;
    create.mutate({ label: trimmed, lifetime_days: lifetime });
  };

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("api_tokens.create.title")}</DialogTitle>
        <DialogDescription>
          {t("api_tokens.create.description")}
        </DialogDescription>
      </DialogHeader>
      <div className="flex flex-col gap-4">
        <div className="flex flex-col gap-1.5 text-sm">
          <label htmlFor="api-token-label" className="font-medium">
            {t("api_tokens.create.name")}
          </label>
          <Input
            id="api-token-label"
            value={label}
            maxLength={LABEL_MAX_CHARS}
            placeholder={t("api_tokens.create.name_placeholder")}
            aria-describedby="api-token-label-hint"
            onChange={(event) => {
              setLabel(event.target.value);
              if (create.isError) create.reset();
            }}
          />
          <span
            id="api-token-label-hint"
            className="text-xs text-muted-foreground"
          >
            {t("api_tokens.create.name_hint")}
          </span>
        </div>

        <div className="flex flex-col gap-1.5 text-sm">
          <label htmlFor="api-token-lifetime" className="font-medium">
            {t("api_tokens.create.expires")}
          </label>
          <Select
            value={option}
            onValueChange={(next) =>
              setOption(typeof next === "string" ? next : null)
            }
          >
            <SelectTrigger id="api-token-lifetime" className="w-full">
              <SelectValue
                placeholder={t("api_tokens.create.expires_placeholder")}
              >
                {option === null ? null : t(optionLabelKey(option))}
              </SelectValue>
            </SelectTrigger>
            <SelectContent align="start">
              {[...LIFETIME_PRESET_DAYS.map(String), CUSTOM].map((value) => (
                <SelectItem key={value} value={value}>
                  {t(optionLabelKey(value))}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {option === CUSTOM ? (
            <DatePicker
              id="api-token-expiry-date"
              aria-label={t("api_tokens.create.custom_date")}
              placeholder={t("api_tokens.create.custom_date_placeholder")}
              selected={fromInputDate(customDate) ?? undefined}
              disabled={[{ before: range.first }, { after: range.last }]}
              onSelect={(date) => {
                if (date) setCustomDate(toInputDate(date));
              }}
              className="w-full"
            />
          ) : null}
          <span
            className={`text-xs ${dateInvalid ? "text-destructive" : "text-muted-foreground"}`}
          >
            <LifetimeHint
              days={days}
              now={now}
              dateInvalid={dateInvalid}
              bounds={bounds}
            />
          </span>
        </div>

        <div className="flex gap-3 rounded-lg border border-border bg-muted/40 p-3 text-sm">
          <ShieldCheck className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
          <div className="flex flex-col gap-1">
            <span className="font-medium">
              {t("api_tokens.create.scope_title")}
            </span>
            <span className="text-muted-foreground">
              <Trans
                i18nKey="api_tokens.create.scope_body"
                components={{ code: <code className="font-mono text-xs" /> }}
              />
            </span>
          </div>
        </div>

        {create.isError ? (
          <Alert variant="destructive">
            <AlertDescription>{t("api_tokens.create.failed")}</AlertDescription>
          </Alert>
        ) : null}
      </div>
      <DialogFooter>
        <Button
          variant="outline"
          onClick={onCancel}
          disabled={create.isPending}
        >
          {t("api_tokens.create.cancel")}
        </Button>
        <Button disabled={!ready} onClick={submit}>
          {t("api_tokens.create.submit")}
        </Button>
      </DialogFooter>
    </>
  );
}

function LifetimeHint({
  days,
  now,
  dateInvalid,
  bounds,
}: {
  days: number | null;
  now: Date;
  dateInvalid: boolean;
  bounds: { min: string; max: string };
}) {
  const { t } = useTranslation();

  if (dateInvalid) {
    return t("api_tokens.create.custom_date_invalid", {
      min: formatDate(bounds.min, DATE_PATTERN),
      max: formatDate(bounds.max, DATE_PATTERN),
    });
  }
  if (days === null) return t("api_tokens.create.expires_hint");
  return t("api_tokens.create.expires_on", {
    date: formatDate(expiryAfter(days, now).toISOString(), DATE_PATTERN),
  });
}
