import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { SectionLabel } from "@/components/portal/identities/panel-parts";
import { PersonCombobox } from "@/components/portal/identities/person-combobox";
import { Button } from "@gears-frontx/ui-kit";
import { personDisplayName } from "@/lib/identities/person-display";
import { singlePress } from "@/lib/identities/single-press";

export function AssignSomeoneElse({
  label,
  exclude,
  staged,
  onStage,
  disabled,
  onAssign,
}: {
  label: string;
  exclude: readonly PersonSummary[];
  staged: PersonSummary | null;
  onStage: (person: PersonSummary | null) => void;
  disabled: boolean;
  onAssign: (person: PersonSummary) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);

  return (
    <section className="flex flex-col gap-2">
      <SectionLabel>{label}</SectionLabel>
      <div className="flex items-center gap-2">
        <div className="min-w-0 flex-1">
          <PersonCombobox
            suggested={[]}
            value={staged}
            exclude={exclude}
            label={label}
            placeholder={t("identities.table.choose_person")}
            open={open}
            onOpenChange={setOpen}
            onPick={onStage}
            onRevert={staged ? () => onStage(null) : undefined}
          />
        </div>
        <Button
          type="button"
          size="sm"
          disabled={disabled || !staged}
          aria-label={staged ? t("identities.account.assign_pick", { name: personDisplayName(staged) }) : undefined}
          {...singlePress(() => staged && onAssign(staged))}
        >
          {t("identities.table.assign")}
        </Button>
      </div>
    </section>
  );
}
