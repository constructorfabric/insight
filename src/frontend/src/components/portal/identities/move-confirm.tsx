import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { DecisionConfirm } from "@/components/portal/identities/decision-confirm";
import type { DecidedAccount, Decision } from "@/lib/identities/decision";
import { heldToday, type Move } from "@/lib/identities/match-rows";
import { distinctName } from "@/lib/identities/person-display";

export type MoveDecision = Extract<Decision, { kind: "assign" | "not_a_person" | "separate" }>;

function subjectOf(label: string, accounts: readonly DecidedAccount[], t: TFunction): string {
  return accounts.length === 1
    ? t("identities.confirm.single_account", { label, source: accounts[0].source })
    : t("identities.confirm.several_accounts", { label, count: accounts.length });
}

function wording(
  decision: MoveDecision,
  subject: string,
  accounts: number,
  among: readonly PersonSummary[],
  t: TFunction,
) {
  switch (decision.kind) {
    case "assign": {
      const name = distinctName(decision.person, among, t) ?? t("identities.person.unnamed");
      return {
        title: t("identities.person.move_title", { label: subject, name }),
        consequence: null,
        moves: t("identities.confirm.moves_to", { count: accounts, name }),
        final: null,
        confirmLabel: t("identities.person.move_confirm"),
        destructive: false,
      };
    }
    case "not_a_person":
      return {
        title: t("identities.person.not_a_person_title", { label: subject }),
        consequence: t("identities.person.not_a_person_description", { count: accounts }),
        moves: null,
        final: t("identities.confirm.assign_later", { count: accounts }),
        confirmLabel: t("identities.person.not_a_person_confirm"),
        destructive: true,
      };
    case "separate":
      return {
        title: t("identities.person.separate_title", { label: subject }),
        consequence: t("identities.person.separate_description"),
        moves: null,
        final: t("identities.confirm.assign_later", { count: accounts }),
        confirmLabel: t("identities.person.separate_confirm"),
        destructive: false,
      };
  }
}

export function MoveConfirm({
  label,
  accounts,
  decision,
  move,
  running,
  onConfirm,
  onClose,
}: {
  label: string;
  accounts: readonly DecidedAccount[];
  decision: MoveDecision;
  move: Move;
  running: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const subject = subjectOf(label, accounts, t);
  const { consequence, moves, final, ...words } = wording(decision, subject, accounts.length, move.among, t);
  const held = heldToday(move, accounts.length, t);
  const description = [consequence, held, held ? moves : null, final].filter(Boolean).join(" ");

  return (
    <DecisionConfirm
      onClose={onClose}
      {...words}
      description={description || undefined}
      running={running}
      onConfirm={onConfirm}
    />
  );
}
