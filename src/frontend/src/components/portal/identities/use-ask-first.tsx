import { useState } from "react";

import type { PersonSummary } from "@/api/identity-client";
import { MoveConfirm, type MoveDecision } from "@/components/portal/identities/move-confirm";
import type { DecidedAccount } from "@/lib/identities/decision";
import { askFirst, holdersChanged, type Move } from "@/lib/identities/match-rows";

interface Moving {
  accounts: readonly DecidedAccount[];
  decision: MoveDecision;
  move: Move;
}

export function useAskFirst({
  accounts,
  live,
  people,
  label,
  running,
  decide,
}: {
  accounts: readonly DecidedAccount[];
  live: readonly DecidedAccount[];
  people: readonly PersonSummary[];
  label: string;
  running: boolean;
  decide: (accounts: readonly DecidedAccount[], decision: MoveDecision) => void;
}) {
  const [moving, setMoving] = useState<Moving | null>(null);
  if (moving && holdersChanged(moving.accounts, live)) setMoving(null);

  const ask = (decision: MoveDecision) => {
    const move = askFirst(accounts, decision, people);
    if (move) setMoving({ accounts, decision, move });
    else decide(accounts, decision);
  };

  const confirm = moving ? (
    <MoveConfirm
      label={label}
      accounts={moving.accounts}
      decision={moving.decision}
      move={moving.move}
      running={running}
      onConfirm={() => {
        setMoving(null);
        decide(moving.accounts, moving.decision);
      }}
      onClose={() => setMoving(null)}
    />
  ) : null;
  return { ask, confirm };
}
