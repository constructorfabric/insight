import { useTranslation } from "react-i18next";

import type { BindingHistoryEntry, PersonSummary } from "@/api/identity-client";
import { PersonId } from "@/components/portal/person-id";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { Badge } from "@gears-frontx/ui-kit";
import { formatUtcAge, formatUtcInstant } from "@/lib/format";
import type { AccountRef } from "@/lib/identities/account-key";
import { samePerson } from "@/lib/identities/match-rows";
import { personName } from "@/lib/identities/person-display";
import { accountTrail } from "@/lib/identities/trail";
import { useAccountBinding } from "@/queries/identity-resolution";

const VERB_KEYS: ReadonlyMap<string, string> = new Map([
  ["operator-bind", "identities.history.bind"],
  ["operator-merge", "identities.history.merge"],
  ["operator-detach", "identities.history.detach"],
  ["operator-exclude", "identities.history.exclude"],
  ["login-bootstrap", "identities.history.login_bootstrap"],
  ["roster-mint", "identities.history.roster_mint"],
  ["auto-seed-link", "identities.history.auto_seed_link"],
  ["auto-seed-employee-id-link", "identities.history.auto_seed_employee_id_link"],
]);

export function AccountHistory({
  accountRef,
  known,
}: {
  accountRef: AccountRef;
  known: readonly PersonSummary[];
}) {
  const { t } = useTranslation();
  const binding = useAccountBinding(accountRef);

  if (binding.isLoading) return <CenteredSpinner className="min-h-16" />;
  if (binding.isError || !binding.data) {
    return (
      <ComingSoon
        variant="card"
        state="error"
        label={t("identities.history.load_failed")}
        onRetry={() => void binding.refetch()}
      />
    );
  }

  const events = accountTrail(binding.data.history, binding.data.operations);
  if (events.length === 0) {
    return (
      <p className="text-sm text-muted-foreground">{t("identities.history.none")}</p>
    );
  }

  return (
    <ol className="flex flex-col gap-2">
      {events.map((event) => (
        <HistoryRow
          key={event.key}
          entry={event.entry}
          comment={event.comment}
          known={known}
        />
      ))}
    </ol>
  );
}

function HistoryRow({
  entry,
  comment,
  known,
}: {
  entry: BindingHistoryEntry;
  comment?: string;
  known: readonly PersonSummary[];
}) {
  const { t } = useTranslation();
  const reason = entry.reason?.trim() || undefined;
  const verbKey = reason ? VERB_KEYS.get(reason) : undefined;
  const target = entry.person ?? known.find((person) => samePerson(person, entry));
  const targetName = target ? personName(target) : null;
  const authorName = entry.author ? personName(entry.author) : null;

  return (
    <li className="rounded-md border p-2">
      <div className="flex items-center gap-2">
        <Badge variant="outline">
          {verbKey ? t(verbKey) : (reason ?? t("identities.history.linked"))}
        </Badge>
        <span className="ms-auto text-xs text-muted-foreground">
          {formatUtcInstant(entry.recorded_at, "d MMM yyyy, HH:mm")}
          <span className="opacity-70">{` (${formatUtcAge(entry.recorded_at)})`}</span>
        </span>
      </div>
      <div className="mt-1.5 flex flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
        <span>{t("identities.history.to")}</span>
        {targetName ? (
          <span className="font-medium text-foreground">{targetName}</span>
        ) : (
          <PersonId id={entry.person_id} />
        )}
        <span className="ms-auto">
          {!entry.by_operator
            ? t("identities.history.by_automation")
            : authorName
              ? t("identities.history.by_name", { name: authorName })
              : t("identities.history.by_operator")}
        </span>
      </div>
      {comment ? (
        <p className="mt-1.5 border-s-2 ps-2 text-xs text-foreground italic select-text">
          {comment}
        </p>
      ) : null}
    </li>
  );
}
