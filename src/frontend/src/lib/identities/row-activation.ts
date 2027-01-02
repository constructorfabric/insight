export function activatesRow(event: React.MouseEvent<HTMLElement>): boolean {
  if (event.target instanceof Element && event.target.closest("button, a")) {
    return false;
  }
  const selection = window.getSelection();
  return !selection || selection.isCollapsed;
}

export function activatesRowByKey(
  event: React.KeyboardEvent<HTMLElement>,
): boolean {
  if (event.key !== "Enter" && event.key !== " ") return false;
  return event.target === event.currentTarget;
}

export function rowActivation<T extends HTMLElement>(
  activate: (event: React.MouseEvent<T> | React.KeyboardEvent<T>) => void,
) {
  return {
    tabIndex: 0,
    onClick: (event: React.MouseEvent<T>) => {
      if (activatesRow(event)) activate(event);
    },
    onKeyDown: (event: React.KeyboardEvent<T>) => {
      if (!activatesRowByKey(event)) return;
      event.preventDefault();
      activate(event);
    },
  };
}
