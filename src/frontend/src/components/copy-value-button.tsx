import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { toast, Button } from "@gears-frontx/ui-kit";

import { cn } from "@/lib/utils";

const COPIED_RESET_MS = 1500;

export function CopyValueButton({
  value,
  title,
  copyLabel = "Copy",
  copiedLabel = "Copied",
  errorMessage = "Unable to copy",
  label,
  className,
}: {
  value: string;
  title?: string;
  label?: string;
  copyLabel?: string;
  copiedLabel?: string;
  errorMessage?: string;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  const resetTimer = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (resetTimer.current != null) window.clearTimeout(resetTimer.current);
    },
    [],
  );

  async function copyValue(): Promise<void> {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      if (resetTimer.current != null) window.clearTimeout(resetTimer.current);
      resetTimer.current = window.setTimeout(
        () => setCopied(false),
        COPIED_RESET_MS,
      );
    } catch {
      setCopied(false);
      toast.add({ type: "error", title: errorMessage });
    }
  }

  return (
    <Button
      type="button"
      size="sm"
      className={cn(
        "shrink-0",
        className,
      )}
      variant={label ? "outline" : "ghost"}
      aria-label={label ? undefined : copied ? copiedLabel : `${copyLabel} ${value}`}
      title={label ? undefined : copied ? copiedLabel : (title ?? copyLabel)}
      onClick={(event) => {
        event.stopPropagation();
        void copyValue();
      }}
      icon={copied ? <Check /> : <Copy />}
    >
      {label ? (copied ? copiedLabel : label) : null}
    </Button>
  );
}
