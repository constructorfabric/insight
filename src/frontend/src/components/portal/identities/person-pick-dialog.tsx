import type { PersonSummary } from "@/api/identity-client";
import { PersonCombobox } from "@/components/portal/identities/person-combobox";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@gears-frontx/ui-kit";

export function PersonPickDialog({
  title,
  exclude,
  suggested = [],
  emptyHint,
  onPick,
  onClose,
}: {
  title: string;
  exclude?: readonly PersonSummary[];
  suggested?: readonly PersonSummary[];
  emptyHint?: string;
  onPick: (person: PersonSummary) => void;
  onClose: () => void;
}) {
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[min(29rem,85vh)] flex-col content-start sm:max-w-lg">
        {/* WORKAROUND: the kit header leaves no room for the close button, so a long title wraps before it. */}
        <DialogHeader className="pe-14">
          <DialogTitle>{title}</DialogTitle>
        </DialogHeader>
        <PersonCombobox
          inline
          suggested={suggested.map((person) => ({ person, hasEmail: false, holds: false }))}
          exclude={exclude}
          hint={emptyHint}
          onPick={onPick}
        />
      </DialogContent>
    </Dialog>
  );
}
