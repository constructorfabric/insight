import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { AccountMatch, PersonAccountEntry, PersonSummary } from "@/api/identity-client";
import { CopyValueButton } from "@/components/copy-value-button";
import { AccountPicker } from "@/components/portal/identities/account-picker";
import { AdminRoleControl } from "@/components/portal/identities/admin-role-control";
import { MergeDialog } from "@/components/portal/identities/merge-dialog";
import { MoveConfirm, type MoveDecision } from "@/components/portal/identities/move-confirm";
import { DecisionReport, SectionLabel } from "@/components/portal/identities/panel-parts";
import { PersonAccounts } from "@/components/portal/identities/person-accounts";
import { PersonPickDialog } from "@/components/portal/identities/person-pick-dialog";
import { rowActionAt } from "@/components/portal/identities/row-focus";
import { PersonMarks } from "@/components/portal/person-cell";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { Button } from "@gears-frontx/ui-kit";
import { accountLabel } from "@/lib/identities/account-display";
import { accountKey, type AccountRef } from "@/lib/identities/account-key";
import { type DecidedAccount, type Decision, peopleOf } from "@/lib/identities/decision";
import { samePerson } from "@/lib/identities/match-rows";
import { personName } from "@/lib/identities/person-display";
import { normalizePersonId } from "@/lib/metrics/entity";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";
import type { DecideAccounts } from "@/lib/identities/use-decide";
import {
  MAX_SEARCH_CHARS,
  useAccountBinding,
  usePersonAccounts,
  usePersonList,
  useReadAccountBinding,
} from "@/queries/identity-resolution";

const NOTHING_APPLIED = { applied: 0, already_decided: 0, items: [] };

const same = (left: string | null | undefined, right: string) =>
  right !== "" && left?.trim().toLowerCase() === right;

function useLookalikes(person: PersonSummary): { people: PersonSummary[]; ready: boolean } {
  const email = person.email?.trim().toLowerCase() ?? "";
  const name = personName(person)?.toLowerCase() ?? "";
  const byEmail = usePersonList(email.slice(0, MAX_SEARCH_CHARS), "match");
  const byName = usePersonList(name.slice(0, MAX_SEARCH_CHARS), "match");

  const self = normalizePersonId(person.person_id);
  const found = [byEmail, byName].flatMap((list) => list.data?.pages[0]?.items ?? []);
  const lookalikes = found.filter(
    (other) =>
      normalizePersonId(other.person_id) !== self &&
      (same(other.email, email) || same(personName(other), name)),
  );
  const people = [...new Map(lookalikes.map((other) => [normalizePersonId(other.person_id), other])).values()];
  return { people, ready: !byEmail.isLoading && !byName.isLoading };
}

function MergePick({
  person,
  title,
  onPick,
  onClose,
}: {
  person: PersonSummary;
  title: string;
  onPick: (other: PersonSummary) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const lookalikes = useLookalikes(person);
  return (
    <PersonPickDialog
      title={title}
      exclude={[person]}
      suggested={lookalikes.people}
      emptyHint={lookalikes.ready ? t("identities.person.merge_no_lookalikes") : undefined}
      onPick={onPick}
      onClose={onClose}
    />
  );
}

type Step =
  | { kind: "idle" }
  | { kind: "reassign"; account: PersonAccountEntry }
  | { kind: "move"; account: DecidedAccount; from: PersonSummary; decision: MoveDecision }
  | { kind: "merge_pick" }
  | { kind: "merge"; other: PersonSummary };

export function PersonPanel({
  person,
  running,
  onDecide,
  onMerged,
}: {
  person: PersonSummary;
  running: boolean;
  onDecide: DecideAccounts;
  onMerged: (kept: PersonSummary) => void;
}) {
  const { t } = useTranslation();
  const owned = usePersonAccounts(person.person_id);
  const readBinding = useReadAccountBinding();
  const [adding, setAdding] = useState(false);
  const [step, setStep] = useState<Step>({ kind: "idle" });
  const [report, setReport] = useState<SequenceReport | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const accountList = useRef<HTMLElement>(null);
  const addField = useRef<HTMLInputElement>(null);
  const focusAfter = useRef<{ key: string; index: number } | null>(null);

  const name = personName(person) ?? t("identities.person.unnamed");
  const accounts = owned.data?.accounts ?? [];
  const close = () => setStep({ kind: "idle" });

  const focusIsFree = () => {
    const active = document.activeElement;
    const root = panel.current;
    return !active || !root || active.contains(root);
  };
  useEffect(() => {
    const after = focusAfter.current;
    if (!after || !owned.data || accounts.some((each) => accountKey(each) === after.key)) return;
    focusAfter.current = null;
    if (!focusIsFree()) return;
    const list = accountList.current;
    (rowActionAt(list, after.index) ?? rowActionAt(list, after.index - 1) ?? addField.current)?.focus();
  });

  const stillOwned = (account: AccountRef) =>
    owned.data === undefined || accounts.some((each) => accountKey(each) === accountKey(account));
  const fromOther = step.kind === "move" && !samePerson(step.from, person);
  const binding = useAccountBinding(fromOther ? step.account : null);
  const liveHolder = binding.data?.person_id ? normalizePersonId(binding.data.person_id) : null;
  const holderChanged =
    (step.kind === "reassign" && !stillOwned(step.account)) ||
    (step.kind === "move" &&
      (fromOther
        ? binding.data !== undefined && liveHolder !== normalizePersonId(step.from.person_id)
        : !stillOwned(step.account)));
  if (holderChanged) close();

  const decide = async (chosen: readonly DecidedAccount[], decision: Decision) => {
    close();
    const report = await onDecide(chosen, decision);
    if (report) setReport(report);
    if (report?.failure !== null || report.outcome.applied === 0) focusAfter.current = null;
  };
  const held = (account: PersonAccountEntry): DecidedAccount => ({
    ...account,
    bound_to: person.person_id,
  });
  // SAFETY: the search can show an account as free that someone holds now, so an add reads the live holder first.
  const add = async (account: AccountMatch) => {
    // INVARIANT: the picked result locks and then leaves the list, so the focus waits in the search for the next pick.
    addField.current?.focus();
    setAdding(true);
    const live = await readBinding(account).catch(() => null);
    setAdding(false);
    if (!live) {
      setReport({ outcome: NOTHING_APPLIED, failure: t("identities.person.binding_failed") });
      return;
    }

    const holder = live.person_id ?? null;
    const chosen = { ...account, bound_to: holder };
    if (holder && normalizePersonId(holder) !== normalizePersonId(person.person_id)) {
      const entry = live.history.find((each) => normalizePersonId(each.person_id) === normalizePersonId(holder));
      const searched = account.person && samePerson(account.person, { person_id: holder }) ? account.person : null;
      const from = entry?.person ?? searched ?? { person_id: holder };
      setStep({ kind: "move", account: chosen, from, decision: { kind: "assign", person } });
      return;
    }
    void decide([chosen], { kind: "assign", person });
  };

  return (
    <div ref={panel} className="flex flex-col gap-5">
      <header className="flex flex-wrap items-center gap-2 empty:hidden">
        <PersonMarks person={person} />
      </header>

      <DecisionReport report={report} />

      <section ref={accountList} className="flex flex-col gap-2">
        <SectionLabel>{t("identities.person.accounts", { count: accounts.length })}</SectionLabel>
        {owned.isLoading ? (
          <CenteredSpinner className="min-h-16" />
        ) : owned.isError ? (
          <ComingSoon
            variant="card"
            state="error"
            label={t("identities.person.accounts_failed")}
            onRetry={() => void owned.refetch()}
          />
        ) : (
          <PersonAccounts
            person={person}
            accounts={accounts}
            running={running}
            onDecide={(account, decision) =>
              setStep({ kind: "move", account: held(account), from: person, decision })
            }
            onReassign={(account) => setStep({ kind: "reassign", account })}
          />
        )}
      </section>

      <section className="flex flex-col gap-2">
        <SectionLabel>{t("identities.person.add_account")}</SectionLabel>
        <AccountPicker
          ref={addField}
          placeholder={t("identities.person.find_account")}
          excludeKeys={accounts.map(accountKey)}
          disabled={running || adding}
          onPick={(account) => void add(account)}
        />
      </section>

      {/* SAFETY: the drawer cannot see a person of the same name, so the admin role names the job title too. */}
      <AdminRoleControl
        key={person.person_id}
        personId={person.person_id}
        name={person.job_title?.trim() ? t("identities.merge.named", { name, detail: person.job_title.trim() }) : name}
      />

      <section className="flex flex-col items-start gap-2">
        <SectionLabel>{t("identities.review.other_decisions")}</SectionLabel>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={running}
          onClick={() => setStep({ kind: "merge_pick" })}
        >
          {t("identities.person.merge")}
        </Button>
      </section>

      <div>
        <CopyValueButton
          value={person.person_id}
          label={t("identities.person.copy_id")}
          copiedLabel={t("common.copied")}
          errorMessage={t("common.copy_failed")}
        />
      </div>

      {step.kind === "reassign" ? (
        <PersonPickDialog
          title={t("identities.person.reassign_title", {
            account: t("identities.confirm.single_account", {
              label: accountLabel(step.account),
              source: step.account.source,
            }),
          })}
          exclude={[person]}
          onPick={(other) =>
            setStep({
              kind: "move",
              account: held(step.account),
              from: person,
              decision: { kind: "assign", person: other },
            })
          }
          onClose={close}
        />
      ) : null}
      {step.kind === "move" ? (
        <MoveConfirm
          label={accountLabel(step.account)}
          accounts={[step.account]}
          decision={step.decision}
          move={{ from: [step.from], count: 1, among: [step.from, person, ...peopleOf(step.decision)] }}
          running={running}
          onConfirm={() => {
            const leaving = accountKey(step.account);
            const index = accounts.findIndex((each) => accountKey(each) === leaving);
            if (!fromOther) focusAfter.current = { key: leaving, index };
            void decide([step.account], step.decision);
          }}
          onClose={close}
        />
      ) : null}
      {step.kind === "merge_pick" ? (
        <MergePick
          person={person}
          title={t("identities.person.merge_title", { name })}
          onPick={(other) => setStep({ kind: "merge", other })}
          onClose={close}
        />
      ) : null}
      {step.kind === "merge" ? (
        <MergeDialog people={[person, step.other]} onMerged={onMerged} onClose={close} />
      ) : null}
    </div>
  );
}
