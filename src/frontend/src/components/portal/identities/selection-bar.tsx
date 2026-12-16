import { X } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { DecisionConfirm } from "@/components/portal/identities/decision-confirm";
import { PersonPickDialog } from "@/components/portal/identities/person-pick-dialog";
import { PersonLine } from "@/components/portal/person-cell";
import {
  Button,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@gears-frontx/ui-kit";
import { accountKey } from "@/lib/identities/account-key";
import { type DecidedAccount, type Decision, peopleOf } from "@/lib/identities/decision";
import {
  bulkConfirm,
  bulkMove,
  choicesChanged,
  heldToday,
  holderId,
  holdersChanged,
  type MatchRow,
  type Move,
} from "@/lib/identities/match-rows";
import { distinctName } from "@/lib/identities/person-display";
import type { DecideAccounts } from "@/lib/identities/use-decide";
import { normalizePersonId } from "@/lib/metrics/entity";
import { TEXT_NAME } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

type Step =
  | { kind: "closed" }
  | { kind: "pick" }
  | { kind: "confirm_each"; opened: readonly DecidedAccount[]; choices: ReadonlyMap<string, PersonSummary> }
  | { kind: "assign"; person: PersonSummary; opened: readonly DecidedAccount[] }
  | { kind: "not_a_person"; opened: readonly DecidedAccount[] };

function peopleById(rows: readonly MatchRow[]): Map<string, PersonSummary> {
  return new Map(
    rows.flatMap((row) =>
      row.suggested.map(({ person }) => [normalizePersonId(person.person_id), person] as const),
    ),
  );
}

interface ListedAccount {
  key: string;
  account: string;
  person: string;
}

function AccountTable({ label, head, accounts }: { label: string; head: string; accounts: readonly ListedAccount[] }) {
  const { t } = useTranslation();
  return (
    <Table label={label} density="compact" containerClassName="max-h-60 rounded-md border">
      <TableHeader>
        <TableRow>
          <TableHead className="w-full">{t("identities.table.account")}</TableHead>
          <TableHead>{head}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {accounts.map(({ key, account, person }) => (
          <TableRow key={key}>
            <TableCell className="max-w-0 truncate">{account}</TableCell>
            <TableCell className="truncate">{person}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}

export function SelectionBar({
  rows,
  running,
  onDecide,
  onClear,
}: {
  rows: readonly MatchRow[];
  running: boolean;
  onDecide: DecideAccounts;
  onClear: () => void;
}) {
  const { t } = useTranslation();
  const [step, setStep] = useState<Step>({ kind: "closed" });
  const [failure, setFailure] = useState<string | null>(null);
  const assignButton = useRef<HTMLButtonElement>(null);

  const accounts = rows.flatMap((row) => row.accounts);
  const count = accounts.length;
  const each = bulkConfirm(rows);
  const people = peopleById(rows);
  const among = [...people.values(), ...peopleOf(each.decision), ...(step.kind === "assign" ? [step.person] : [])];
  const named = (person: PersonSummary) => distinctName(person, among, t) ?? t("identities.person.unnamed");
  const withMove = (description: string, move: Move | null, accounts: number) =>
    [description, heldToday(move, accounts, t)].filter(Boolean).join(" ");
  const listed = (person: (account: DecidedAccount, filled: PersonSummary | null) => string | null) =>
    rows.flatMap(({ label, accounts, filled }) =>
      accounts.flatMap((account) => {
        const name = person(account, filled);
        if (name === null) return [];
        const shown = t("identities.confirm.single_account", { label, source: account.source });
        return [{ key: accountKey(account), account: shown, person: name }];
      }),
    );
  const holders = () =>
    listed((account) => {
      const holder = holderId(account);
      if (!holder) return t("identities.selection.nobody");
      return named(people.get(holder) ?? { person_id: holder });
    });

  const close = () => {
    setStep({ kind: "closed" });
    setFailure(null);
  };
  // SAFETY: a confirm names who holds and who gets each account, so it closes when either changes before the admin confirms.
  const changed =
    "opened" in step &&
    (holdersChanged(step.opened, accounts) ||
      (step.kind === "confirm_each" && choicesChanged(step.choices, each.decision.people)));
  if (changed && !running && failure === null) close();
  const decide = async (chosen: readonly DecidedAccount[], decision: Decision) => {
    const report = await onDecide(chosen, decision);
    if (report === null) return;
    if (report.failure === null) close();
    else setFailure(report.failure);
  };
  const confirm = (props: {
    title: string;
    description: string;
    confirmLabel: string;
    destructive?: boolean;
    accounts: readonly DecidedAccount[];
    decision: Decision;
    keepsBar?: boolean;
    children?: React.ReactNode;
  }) => (
    <DecisionConfirm
      onClose={close}
      // INVARIANT: Assign to… renders while any row stays ticked, unlike the button that opened the dialog.
      finalFocus={props.keepsBar ? assignButton : undefined}
      title={props.title}
      description={props.description}
      confirmLabel={props.confirmLabel}
      destructive={props.destructive}
      running={running}
      error={failure}
      onConfirm={() => void decide(props.accounts, props.decision)}
    >
      {props.children}
    </DecisionConfirm>
  );

  return (
    <div
      role="region"
      aria-label={t("identities.selection.count", { count: rows.length })}
      className="flex flex-wrap items-center gap-2"
    >
      <Button
        type="button"
        size="sm"
        variant="ghost"
        icon={<X />}
        aria-label={t("identities.selection.clear")}
        disabled={running}
        onClick={onClear}
      />
      <span className={cn(TEXT_NAME, "tabular-nums")}>
        <span className="max-md:hidden">{t("identities.selection.count", { count: rows.length })}</span>
        <span className="md:hidden" aria-hidden>
          {rows.length}
        </span>
      </span>
      {each.rows > 0 ? (
        <Button
          type="button"
          size="sm"
          disabled={running}
          onClick={() => setStep({ kind: "confirm_each", opened: accounts, choices: each.decision.people })}
        >
          {each.rows < rows.length
            ? t("identities.selection.confirm_some", { count: each.rows, total: rows.length })
            : t("identities.selection.confirm", { count: each.rows })}
        </Button>
      ) : null}
      <Button
        ref={assignButton}
        type="button"
        size="sm"
        variant="outline"
        disabled={running}
        onClick={() => setStep({ kind: "pick" })}
      >
        {t("identities.selection.assign")}
      </Button>
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={running}
        onClick={() => setStep({ kind: "not_a_person", opened: accounts })}
      >
        {t("identities.selection.not_a_person")}
      </Button>

      {step.kind === "confirm_each"
        ? confirm({
            title: t("identities.selection.confirm_title", { count: each.accounts.length }),
            description: withMove(
              t("identities.selection.confirm_description"),
              each.move,
              each.accounts.length,
            ),
            confirmLabel: t("identities.selection.confirm_confirm"),
            accounts: each.accounts,
            decision: each.decision,
            keepsBar: each.rows < rows.length,
            children: (
              <>
                <AccountTable
                  label={t("identities.selection.confirm_list")}
                  head={t("identities.table.person")}
                  accounts={listed((_account, filled) => (filled ? named(filled) : null))}
                />
                {each.rows < rows.length ? (
                  <p className="text-sm text-muted-foreground">
                    {t("identities.selection.confirm_skipped", { count: rows.length - each.rows })}
                  </p>
                ) : null}
              </>
            ),
          })
        : null}

      {step.kind === "pick" ? (
        <PersonPickDialog
          title={t("identities.selection.pick_title", { count })}
          suggested={[...people.values()]}
          onPick={(person) => setStep({ kind: "assign", person, opened: accounts })}
          onClose={close}
        />
      ) : null}

      {step.kind === "assign"
        ? confirm({
            title: t("identities.selection.assign_title", {
              count,
              name: named(step.person),
            }),
            description: withMove(
              t("identities.selection.assign_description"),
              bulkMove(rows, { kind: "assign", person: step.person }),
              count,
            ),
            confirmLabel: t("identities.selection.assign_confirm"),
            accounts,
            decision: { kind: "assign", person: step.person },
            children: (
              <>
                <PersonLine person={step.person} />
                <AccountTable
                  label={t("identities.selection.holders_list")}
                  head={t("identities.selection.holds_today")}
                  accounts={holders()}
                />
              </>
            ),
          })
        : null}

      {step.kind === "not_a_person"
        ? confirm({
            title: t("identities.selection.not_a_person_title", { count }),
            description: [
              withMove(
                t("identities.person.not_a_person_description", { count }),
                bulkMove(rows, { kind: "not_a_person" }),
                count,
              ),
              t("identities.confirm.assign_later", { count }),
            ].join(" "),
            confirmLabel: t("identities.selection.not_a_person_confirm"),
            destructive: true,
            accounts,
            decision: { kind: "not_a_person" },
            children: (
              <AccountTable
                label={t("identities.selection.holders_list")}
                head={t("identities.selection.holds_today")}
                accounts={holders()}
              />
            ),
          })
        : null}
    </div>
  );
}
