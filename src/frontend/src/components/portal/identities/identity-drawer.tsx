import { useRef } from "react";

import {
  Sheet,
  SheetContent,
  type SheetContentProps,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@gears-frontx/ui-kit";

export interface DrawerContent {
  title: string;
  description?: string;
  body: React.ReactNode;
}

export function IdentityDrawer({
  content,
  finalFocus,
  onClose,
}: {
  content: DrawerContent | null;
  finalFocus?: SheetContentProps["finalFocus"];
  onClose: () => void;
}) {
  const panel = useRef<HTMLDivElement>(null);

  return (
    <Sheet open={content !== null} onOpenChange={(open) => !open && onClose()}>
      {content ? (
        <SheetContent
          ref={panel}
          side="right"
          // WORKAROUND: Base UI draws no backdrop for a dialog nested in the drawer, so the drawer draws the modal scrim for it.
          // INVARIANT: the 4 px gap plus the 16 px header padding make the 20 px that separates the sections of the body.
          className="content-start gap-1 [--sheet-inset:var(--space-4)] max-sm:w-full sm:max-w-xl data-nested-dialog-open:after:fixed data-nested-dialog-open:after:inset-0 data-nested-dialog-open:after:z-10 data-nested-dialog-open:after:bg-(--overlay-modal)"
          // SAFETY: the first control of a drawer can be a decision, and the Enter that opened the drawer must not reach it.
          initialFocus={panel}
          finalFocus={finalFocus}
        >
          <SheetHeader>
            <SheetTitle className="truncate pr-8 leading-(--control-height-md)">{content.title}</SheetTitle>
            {content.description ? (
              <SheetDescription className="truncate">{content.description}</SheetDescription>
            ) : null}
          </SheetHeader>
          {content.body}
        </SheetContent>
      ) : null}
    </Sheet>
  );
}
