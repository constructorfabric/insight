// SAFETY: a decision has no undo. After one decision the next row slides under the pointer and
// the focus, so the second click of a double click, or a held Enter, would decide that row too.
export function singlePress(run: () => void) {
  return {
    onClick: (event: React.MouseEvent) => {
      if (event.detail <= 1) run();
    },
    onKeyDown: (event: React.KeyboardEvent) => {
      if (event.key === "Enter" && event.repeat) event.preventDefault();
    },
  };
}
