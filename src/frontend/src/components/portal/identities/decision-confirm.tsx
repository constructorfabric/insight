import { TriangleAlert } from "lucide-react";
import { useRef } from "react";
import { useTranslation } from "react-i18next";

import {
  Alert,
  AlertDescription,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  type AlertDialogContentProps,
  Button,
} from "@gears-frontx/ui-kit";

export function DecisionConfirm({
  title,
  description,
  children,
  confirmLabel,
  destructive = false,
  running,
  confirmDisabled = false,
  error = null,
  finalFocus,
  onConfirm,
  onClose,
}: {
  title: string;
  description?: string;
  children?: React.ReactNode;
  confirmLabel: string;
  destructive?: boolean;
  running: boolean;
  confirmDisabled?: boolean;
  error?: string | null;
  finalFocus?: AlertDialogContentProps["finalFocus"];
  onConfirm: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const cancel = useRef<HTMLButtonElement>(null);
  const close = () => {
    if (!running) onClose();
  };

  return (
    <AlertDialog open onOpenChange={(open) => !open && close()}>
      {/* SAFETY: a decision has no undo, so the dialog opens on Cancel and a stray Enter decides nothing. */}
      <AlertDialogContent initialFocus={cancel} finalFocus={finalFocus}>
        <AlertDialogHeader>
          <AlertDialogTitle className="text-balance">{title}</AlertDialogTitle>
          {description ? <AlertDialogDescription>{description}</AlertDialogDescription> : null}
        </AlertDialogHeader>
        {children || error ? (
          <div className="flex flex-col gap-3">
            {children}
            {error ? (
              <Alert variant="destructive">
                <TriangleAlert />
                <AlertDescription>{error}</AlertDescription>
              </Alert>
            ) : null}
          </div>
        ) : null}
        <AlertDialogFooter>
          <Button ref={cancel} type="button" variant="outline" disabled={running} onClick={close}>
            {t("common.actions.cancel")}
          </Button>
          <Button
            type="button"
            variant={destructive ? "destructive" : "default"}
            disabled={running || confirmDisabled}
            onClick={onConfirm}
          >
            {confirmLabel}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
