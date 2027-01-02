import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

import { OutcomeAlert } from "@/components/portal/outcome-alert";
import { Alert, AlertDescription, Button } from "@gears-frontx/ui-kit";
import type { DecidedAccount } from "@/lib/identities/decision";
import { singlePress } from "@/lib/identities/single-press";
import { TEXT_EYEBROW } from "@/lib/type-scale";
import type { SequenceReport } from "@/lib/identities/use-correction-sequence";
import { useSeparateOffered } from "@/lib/identities/use-separate-offered";

export function SectionLabel({ children }: { children: React.ReactNode }) {
  return <div className={TEXT_EYEBROW}>{children}</div>;
}

export function DecisionReport({ report }: { report: SequenceReport | null }) {
  if (report?.failure == null) return null;
  if (report.outcome.items.length > 0) return <OutcomeAlert outcome={report.outcome} />;
  return (
    <Alert variant="destructive">
      <TriangleAlert />
      <AlertDescription>{report.failure}</AlertDescription>
    </Alert>
  );
}

export function SeparateButton({
  account,
  disabled,
  onSeparate,
}: {
  account: DecidedAccount | undefined;
  disabled: boolean;
  onSeparate: () => void;
}) {
  const { t } = useTranslation();
  const offered = useSeparateOffered(account);
  if (!offered) return null;

  return (
    <Button type="button" variant="outline" size="sm" disabled={disabled} {...singlePress(onSeparate)}>
      {t("identities.review.separate")}
    </Button>
  );
}
