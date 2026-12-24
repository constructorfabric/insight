import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@gears-frontx/ui-kit";

import type { CorrectionResponse } from "@/api/identity-client";
import {
  combineOutcomes,
  fullyDecided,
  refusedCount,
} from "@/lib/identities/outcomes";
import { apiErrorReason } from "@/lib/query-console/api-error";

export interface SequenceReport {
  outcome: CorrectionResponse;
  failure: string | null;
}

type CorrectionThunk = () => Promise<CorrectionResponse>;

const FOLLOW_UP_TOAST_MS = 10_000;
const OWNER_REQUIRED = "owner_role_required";

export interface ToastAction {
  label: string;
  name?: string;
  onClick: () => void;
}

export function useCorrectionSequence() {
  const { t } = useTranslation();
  const [running, setRunning] = useState(false);
  const busy = useRef(false);
  const [failure, setFailure] = useState<string | null>(null);

  const unappliedReason = (outcome: CorrectionResponse): string | null => {
    if (fullyDecided(outcome)) return null;
    const refused = refusedCount(outcome);
    return refused > 0
      ? t("identities.outcomes.toast_refused", { count: refused })
      : t("identities.dialogs.failed");
  };

  const run = async (
    calls: readonly CorrectionThunk[],
    successTitle: (outcome: CorrectionResponse) => string,
    successAction?: (outcome: CorrectionResponse) => ToastAction | null,
  ): Promise<SequenceReport | null> => {
    if (busy.current) return null;
    busy.current = true;
    setRunning(true);
    setFailure(null);

    const landed: CorrectionResponse[] = [];
    let stopped: string | null = null;
    for (const call of calls) {
      try {
        landed.push(await call());
      } catch (error) {
        const reason = apiErrorReason(error, t("identities.dialogs.failed"));
        stopped = reason === OWNER_REQUIRED ? t("identities.dialogs.owner_required") : reason;
        break;
      }
    }
    busy.current = false;
    setRunning(false);

    const outcome = combineOutcomes(landed);
    const reason = stopped ?? unappliedReason(outcome);
    setFailure(reason);
    if (reason !== null) {
      toast.add({
        type: "error",
        title: reason,
        description:
          outcome.applied > 0
            ? t("identities.outcomes.landed", { count: outcome.applied })
            : undefined,
      });
    } else {
      const action = outcome.applied > 0 ? successAction?.(outcome) : null;
      toast.add({
        type: "success",
        title:
          outcome.applied > 0
            ? successTitle(outcome)
            : t("identities.outcomes.toast_already"),
        actionProps: action
          ? { children: action.label, "aria-label": action.name, onClick: action.onClick }
          : undefined,
        timeout: action ? FOLLOW_UP_TOAST_MS : undefined,
      });
    }
    return { outcome, failure: reason };
  };

  return { running, failure, run };
}
