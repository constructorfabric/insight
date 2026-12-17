import { useTranslation } from "react-i18next";
import {
  Alert,
  AlertDescription,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@gears-frontx/ui-kit";

import type { ApiTokenEntry } from "@/api/api-tokens-client";
import { useRevokeApiToken } from "@/queries/api-tokens";

export function ApiTokenRevokeDialog({
  entry,
  onClose,
}: {
  entry: ApiTokenEntry;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const revoke = useRevokeApiToken();

  const failure = revoke.isError ? t("api_tokens.revoke.failed") : null;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !revoke.isPending) onClose();
      }}
    >
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            {t("api_tokens.revoke.title", { label: entry.label })}
          </DialogTitle>
          <DialogDescription>
            {t("api_tokens.revoke.description", { hint: entry.hint })}
          </DialogDescription>
        </DialogHeader>
        {failure ? (
          <Alert variant="destructive">
            <AlertDescription>{failure}</AlertDescription>
          </Alert>
        ) : null}
        <DialogFooter>
          <Button
            variant="outline"
            onClick={onClose}
            disabled={revoke.isPending}
          >
            {t("api_tokens.revoke.cancel")}
          </Button>
          <Button
            variant="destructive"
            disabled={revoke.isPending}
            onClick={() =>
              revoke.mutate(entry.token_id, { onSuccess: onClose })
            }
          >
            {t("api_tokens.revoke.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
