import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { PersonCombobox } from "@/components/portal/identities/person-combobox";
import { rowActionProps, rowPickerProps } from "@/components/portal/identities/row-focus";
import { RowMenu } from "@/components/portal/identities/row-menu";
import { useAskFirst } from "@/components/portal/identities/use-ask-first";
import { Badge, Button, TableCell } from "@gears-frontx/ui-kit";
import type { DecidedAccount, Decision } from "@/lib/identities/decision";
import type { MatchRow, RowAction } from "@/lib/identities/match-rows";
import { singlePress } from "@/lib/identities/single-press";

import { CELL } from "./layout";

const ACTION_LABEL = {
  confirm: { text: "identities.table.confirm", name: "identities.table.confirm_row" },
  assign: { text: "identities.table.assign", name: "identities.table.assign_row" },
} as const satisfies Record<RowAction["kind"], { text: string; name: string }>;

export interface RowHandlers {
  running: boolean;
  deciding: string | null;
  onPick: (row: MatchRow, person: PersonSummary | null) => void;
  onDecide: (key: string, accounts: readonly DecidedAccount[], decision: Decision) => void;
  onOpen: (row: MatchRow) => void;
}

export function MatchCells({
  row,
  opened,
  inlineAction,
  running,
  deciding,
  onPick,
  onDecide,
  onOpen,
}: RowHandlers & { row: MatchRow; opened: boolean; inlineAction: boolean }) {
  const { t } = useTranslation();
  const [picking, setPicking] = useState(false);
  const { key, label, action } = row;
  const { ask, confirm } = useAskFirst({
    accounts: row.accounts,
    live: row.accounts,
    people: row.suggested.map(({ person }) => person),
    label,
    running,
    decide: (accounts, decision) => onDecide(key, accounts, decision),
  });

  const press = (pressed: RowAction) => {
    switch (pressed.kind) {
      case "confirm":
        onDecide(key, row.accounts, pressed.decision);
        return;
      case "assign":
        ask(pressed.decision);
    }
  };

  const actionParts = (
    <>
      {action ? (
        <Button
          type="button"
          size="sm"
          className="min-w-20"
          disabled={running}
          focusableWhenDisabled
          loading={deciding === key}
          aria-label={t(ACTION_LABEL[action.kind].name, { label })}
          {...rowActionProps(key)}
          {...singlePress(() => press(action))}
        >
          {t(ACTION_LABEL[action.kind].text)}
        </Button>
      ) : inlineAction ? (
        <Button key="reserve" type="button" size="sm" tabIndex={-1} aria-hidden className="invisible min-w-20">
          {t("identities.table.assign")}
        </Button>
      ) : null}
      {confirm}
    </>
  );

  return (
    <>
      <TableCell role="cell" className={CELL.account}>
        <button
          type="button"
          aria-haspopup="dialog"
          aria-expanded={opened}
          title={`${label}\n${row.detail}`}
          className="flex min-w-0 flex-col items-start rounded-sm text-left select-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          onClick={() => onOpen(row)}
        >
          <span className="flex h-5 max-w-full items-center gap-2">
            <span className="truncate font-medium hover:underline">{label}</span>
            {row.mark ? <Badge variant="outline">{row.mark}</Badge> : null}
          </span>
          <span className="max-w-full truncate text-muted-foreground">{row.detail}</span>
        </button>
      </TableCell>
      <TableCell role="cell" className={inlineAction ? CELL.personWithAction : CELL.person}>
        <PersonCombobox
          suggested={row.suggested}
          value={row.filled}
          label={t("identities.table.person_for", { label: row.subject })}
          placeholder={row.placeholder}
          shortPlaceholder={row.shortPlaceholder}
          accounts={row.accounts.length}
          open={picking}
          onOpenChange={setPicking}
          onPick={(person) => onPick(row, person)}
          onRevert={row.staged ? () => onPick(row, null) : undefined}
          offered={row.offered}
          triggerProps={rowPickerProps(row.key)}
        />
        {inlineAction ? actionParts : null}
      </TableCell>
      {inlineAction ? null : (
        <TableCell role="cell" className={CELL.action}>
          {actionParts}
        </TableCell>
      )}
      <TableCell role="cell" className={CELL.more}>
        <RowMenu
          row={row}
          running={running}
          onDecide={ask}
          onOpen={() => onOpen(row)}
        />
      </TableCell>
    </>
  );
}
