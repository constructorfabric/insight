import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Ellipsis } from "lucide-react";
import type { CellAction } from "@gears-frontx/frontx-dashboard-root";
import { toast } from "@gears-frontx/ui-kit";

import {
  DefinitionChanged,
  type DashboardRead,
  type DashboardWidget,
  type Dependents,
  type WidgetSize,
} from "@/api/custom-client";
import { refusal } from "@/components/custom/refusal";
import {
  WidgetMenu,
  type OtherBoards,
  type WidgetMenuTarget,
} from "@/components/custom/widget-menu";
import {
  chartChoices,
  chartKind,
  detailColumns,
  switchedTo,
  type ChartKind,
} from "@/lib/custom/chart-types";
import { dashboardItems } from "@/lib/custom/dashboard-items";
import { placeOf, resized, widgetSize } from "@/lib/custom/widget-size";
import {
  dependentsQuery,
  metricQuery,
  useChangeDashboardBody,
  useChangeDashboardWidget,
} from "@/queries/custom";

const RESIZE_FAILED = "The widget could not be resized.";
const RETYPE_FAILED = "The chart type could not be changed.";
const CHANGED_MEANWHILE =
  "The board changed after it was opened. Try again on the board as it is now.";

interface Refocus {
  place: number;
  from: HTMLElement;
}

export function useWidgetMenu(id: string, read: DashboardRead) {
  const [shown, setShown] = useState<{
    target: WidgetMenuTarget;
    open: boolean;
  }>();
  const refocus = useRef<Refocus>(undefined);
  const savedPlace = useRef<number>(undefined);
  const drawnButtons = useRef(new Map<number, HTMLElement>());

  // INVARIANT: a failed save puts the board back, which draws its cells again, so the button drawn now gives the focus to the next one.
  const failed = (error: unknown, fallback: string) => {
    const place = savedPlace.current;
    const from =
      place === undefined ? undefined : drawnButtons.current.get(place);
    if (place !== undefined && from) refocus.current = { place, from };
    toast.add({
      type: "error",
      title:
        error instanceof DefinitionChanged
          ? CHANGED_MEANWHILE
          : refusal(error, fallback),
    });
  };
  const changeBody = useChangeDashboardBody(id, (error) =>
    failed(error, RESIZE_FAILED)
  );
  const changeWidget = useChangeDashboardWidget(id, (error) =>
    failed(error, RETYPE_FAILED)
  );

  const open = shown?.open === true;
  const widget = shown?.target.widget;
  const detail = widget?.body.detail;
  const detailMetric = useQuery({
    ...metricQuery(detail ?? ""),
    enabled: open && detail !== undefined,
  });
  const charts = widget
    ? chartChoices(
        widget.body,
        detailMetric.data && detailColumns(detailMetric.data)
      )
    : [];
  const holders = useQuery({
    ...dependentsQuery("widgets", widget?.id ?? ""),
    enabled: open && charts.length > 0,
    staleTime: 0,
  });

  const focusAgain = (button: HTMLElement, place: number) => {
    const pending = refocus.current;
    if (pending?.place !== place || pending.from === button) return;
    refocus.current = undefined;
    button.focus();
  };

  const action = (drawn: DashboardWidget, place: number): CellAction => {
    const title = drawn.body.title ?? drawn.name;
    let button: HTMLButtonElement | null = null;

    return {
      label: `More for ${title}`,
      icon: <Ellipsis />,
      buttonRef: (element) => {
        button = element;
        if (!element) return;
        focusAgain(element, place);
        drawnButtons.current.set(place, element);
      },
      menu: { open: open && shown.target.place === place },
      onSelect: () => {
        if (!button) return;
        refocus.current = undefined;
        setShown({
          target: {
            widget: drawn,
            title,
            place,
            anchor: button,
            at: button.getBoundingClientRect(),
          },
          open: true,
        });
      },
    };
  };

  if (!shown) return { action, menu: null };

  const { target } = shown;
  const size = sizeAt(read, target.place);
  const chart = chartKind(target.widget.body);
  // INVARIANT: the board reloads its cells after a change, so the new More button at this place takes the focus.
  const keepFocus = () => {
    savedPlace.current = target.place;
    refocus.current = { place: target.place, from: target.anchor };
  };

  const resize = (next: WidgetSize) => {
    if (next === size) return;
    keepFocus();
    const { place, widget: resizing } = target;
    changeBody.mutate((body) => {
      const at = placeOf(body, place, resizing.id);
      return at === undefined ? undefined : resized(body, at, next);
    });
  };

  const retype = (kind: ChartKind) => {
    if (kind === chart) return;
    keepFocus();
    changeWidget.mutate({
      id: target.widget.id,
      change: (body) => switchedTo(body, kind),
    });
  };

  const menu = (
    <WidgetMenu
      target={target}
      open={shown.open}
      size={size}
      charts={charts}
      chart={chart}
      otherBoards={otherBoardsOf(holders, id)}
      onOpenChange={(next) => setShown({ target, open: next })}
      onResize={resize}
      onChart={retype}
    />
  );

  return { action, menu };
}

function sizeAt(read: DashboardRead, place: number): WidgetSize {
  const item = dashboardItems(read.body)[place];
  return widgetSize(item && "widget" in item ? item.size : undefined);
}

function otherBoardsOf(
  holders: { data?: Dependents; isError: boolean; isFetching: boolean },
  board: string
): OtherBoards {
  if (holders.isFetching) return { state: "checking" };
  if (holders.isError || !holders.data) return { state: "unknown" };

  const seen = holders.data.holders.filter(
    (holder) => holder.kind === "dashboards" && holder.id !== board
  );
  return { state: "known", count: seen.length + holders.data.hidden };
}
