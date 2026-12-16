import { useTranslation } from "react-i18next";

import { Badge, ToggleGroup, ToggleGroupItem } from "@gears-frontx/ui-kit";
import { parseReviewKind, REVIEW_KINDS, type ReviewKind } from "@/lib/identities/review-kinds";

export function KindChips({
  counts,
  active,
  onChange,
}: {
  counts: Record<ReviewKind, number> | null;
  active: ReviewKind;
  onChange: (kind: ReviewKind) => void;
}) {
  const { t } = useTranslation();

  return (
    <ToggleGroup
      size="sm"
      variant="outline"
      className="flex-wrap"
      value={[active]}
      onValueChange={([next]) => {
        if (next !== undefined) onChange(parseReviewKind(next));
      }}
      aria-label={t("identities.kinds.label")}
    >
      {/* INVARIANT: every chip stays mounted, so typing in the search never moves the toolbar. */}
      {REVIEW_KINDS.map((kind) => (
        <ToggleGroupItem
          key={kind}
          value={kind}
          disabled={counts === null || (counts[kind] === 0 && kind !== active)}
        >
          {t(`identities.kinds.${kind}`)}
          {counts ? <Badge variant="secondary">{counts[kind]}</Badge> : null}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  );
}
