import { Ellipsis } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { MergeDialog } from "@/components/portal/identities/merge-dialog";
import type { MoveDecision } from "@/components/portal/identities/move-confirm";
import {
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@gears-frontx/ui-kit";
import type { MatchRow, RowOffers } from "@/lib/identities/match-rows";
import { singlePress } from "@/lib/identities/single-press";
import { useSeparateOffered } from "@/lib/identities/use-separate-offered";

function DecisionItems({
  offers,
  running,
  onDecide,
  onMerge,
}: {
  offers: RowOffers;
  running: boolean;
  onDecide: (decision: MoveDecision) => void;
  onMerge: () => void;
}) {
  const { t } = useTranslation();
  const separate = useSeparateOffered(offers.separate);
  const merge = offers.merge.length > 0;
  if (!offers.notAPerson && !merge && !separate) return null;

  return (
    <>
      <DropdownMenuSeparator />
      {offers.notAPerson ? (
        <DropdownMenuItem disabled={running} {...singlePress(() => onDecide({ kind: "not_a_person" }))}>
          {t("identities.table.not_a_person")}
        </DropdownMenuItem>
      ) : null}
      {merge ? (
        <DropdownMenuItem disabled={running} onClick={onMerge}>
          {t("identities.review.merge")}
        </DropdownMenuItem>
      ) : null}
      {separate ? (
        <DropdownMenuItem disabled={running} {...singlePress(() => onDecide({ kind: "separate" }))}>
          {t("identities.review.separate")}
        </DropdownMenuItem>
      ) : null}
    </>
  );
}

export function RowMenu({
  row,
  running,
  onDecide,
  onOpen,
}: {
  row: MatchRow;
  running: boolean;
  onDecide: (decision: MoveDecision) => void;
  onOpen: () => void;
}) {
  const { t } = useTranslation();
  const [merging, setMerging] = useState(false);
  const { label, offers } = row;

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <Button
              type="button"
              variant="ghost"
              size="sm"
              icon={<Ellipsis />}
              aria-label={t("identities.table.more", { label })}
            />
          }
        />
        <DropdownMenuContent align="end" className="w-max">
          <DropdownMenuItem onClick={onOpen}>{t("identities.table.open_details")}</DropdownMenuItem>
          <DecisionItems
            offers={offers}
            running={running}
            onDecide={onDecide}
            onMerge={() => setMerging(true)}
          />
        </DropdownMenuContent>
      </DropdownMenu>

      {merging ? (
        <MergeDialog people={offers.merge} onClose={() => setMerging(false)} />
      ) : null}
    </>
  );
}
