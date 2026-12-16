const ACTION = "data-row-action";
const PICKER = "data-row-picker";

export function rowActionProps(key: string): Record<typeof ACTION, string> {
  return { [ACTION]: key };
}

export function rowPickerProps(key: string): Record<typeof PICKER, string> {
  return { [PICKER]: key };
}

export function rowActionOf(root: HTMLElement | null, key: string): HTMLElement | null {
  return root?.querySelector<HTMLElement>(`[${ACTION}="${CSS.escape(key)}"]`) ?? null;
}

export function rowPickerOf(root: HTMLElement | null, key: string): HTMLElement | null {
  return root?.querySelector<HTMLElement>(`[${PICKER}="${CSS.escape(key)}"]`) ?? null;
}

export function firstRowAction(root: HTMLElement | null): HTMLElement | null {
  return root?.querySelector<HTMLElement>(`[${ACTION}]`) ?? null;
}

export function rowActionAt(root: HTMLElement | null, index: number): HTMLElement | null {
  return root?.querySelector<HTMLElement>(`[data-index="${index}"] [${ACTION}]`) ?? null;
}
