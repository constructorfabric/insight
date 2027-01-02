import type { WidgetSize } from "@/api/custom-client";

export const WIDGET_SIZES: readonly { value: WidgetSize; label: string }[] = [
  { value: "small", label: "Small" },
  { value: "medium", label: "Medium" },
  { value: "large", label: "Full width" },
];

export const DEFAULT_SIZE: WidgetSize = "medium";

export interface SizedWidget {
  place: number;
  widget: string;
  size: WidgetSize;
}

interface Layout {
  items?: unknown;
  widgets?: unknown;
}

export function widgetSize(stored: unknown): WidgetSize {
  return (
    WIDGET_SIZES.find((option) => option.value === stored)?.value ??
    DEFAULT_SIZE
  );
}

function shorthandItems(widgets: unknown): { widget: string }[] {
  const named = typeof widgets === "string" ? [widgets] : widgets;
  if (!Array.isArray(named)) return [];

  return named
    .filter((widget): widget is string => typeof widget === "string")
    .map((widget) => ({ widget }));
}

function listedItems({ items, widgets }: Layout): unknown[] | undefined {
  const listed = items ?? shorthandItems(widgets);
  return Array.isArray(listed) ? listed : undefined;
}

function widgetItem(
  item: unknown
): { widget: string; size?: unknown } | undefined {
  if (item === null || typeof item !== "object") return undefined;
  const { widget } = item as { widget?: unknown };
  return typeof widget === "string" ? (item as { widget: string }) : undefined;
}

export function sizedWidgets(document: Layout): SizedWidget[] {
  return (listedItems(document) ?? []).flatMap((item, place) => {
    const found = widgetItem(item);
    if (!found) return [];

    return [{ place, widget: found.widget, size: widgetSize(found.size) }];
  });
}

export function placeOf(
  body: Layout,
  place: number,
  widget: string
): number | undefined {
  const named = (listedItems(body) ?? []).flatMap((item, at) =>
    widgetItem(item)?.widget === widget ? [at] : []
  );
  if (named.includes(place)) return place;

  return named.length === 1 ? named[0] : undefined;
}

export function resized<T extends Layout>(
  body: T,
  place: number,
  size: WidgetSize
): T {
  const listed = listedItems(body);
  if (!listed) return body;

  const { widgets, ...kept } = body;
  const items = listed.map((item, at) => {
    const found = widgetItem(item);
    return at === place && found ? { ...found, size } : item;
  });
  // INVARIANT: a body that holds both forms keeps each widget its shorthand names, so no reference to a widget is lost.
  const drawn = new Set(items.map((item) => widgetItem(item)?.widget));
  const moved =
    body.items === undefined
      ? []
      : shorthandItems(widgets).filter(({ widget }) => !drawn.has(widget));

  return { ...kept, items: [...items, ...moved] } as T;
}
