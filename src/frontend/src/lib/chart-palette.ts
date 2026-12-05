export type HueFamily =
  | "red"
  | "orange"
  | "amber"
  | "lime"
  | "green"
  | "cyan"
  | "blue"
  | "purple"
  | "pink"
  | "neutral";

export interface ChartSlot {
  color: string;
  family: HueFamily;
}

export const CHART_SLOTS: readonly ChartSlot[] = [
  { color: "var(--chart-5)", family: "blue" },
  { color: "var(--chart-4)", family: "amber" },
  { color: "var(--chart-1)", family: "red" },
  { color: "var(--chart-3)", family: "blue" },
  { color: "var(--chart-2)", family: "green" },
  { color: "var(--chart-6)", family: "amber" },
  { color: "var(--chart-7)", family: "purple" },
  { color: "var(--chart-8)", family: "orange" },
  { color: "var(--chart-9)", family: "cyan" },
  { color: "var(--chart-10)", family: "lime" },
  { color: "var(--chart-11)", family: "purple" },
  { color: "var(--chart-12)", family: "pink" },
];

export const CHART_PALETTE: readonly string[] = CHART_SLOTS.map(
  (slot) => slot.color
);

export function chartColor(index: number): string {
  return CHART_PALETTE[index % CHART_PALETTE.length]!;
}
