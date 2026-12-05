import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@gears-frontx/ui-kit";

import type { DashboardWidget, WidgetSize } from "@/api/custom-client";
import type { ChartChoice, ChartKind } from "@/lib/custom/chart-types";
import { WIDGET_SIZES } from "@/lib/custom/widget-size";

export type OtherBoards =
  | { state: "checking" }
  | { state: "unknown" }
  | { state: "known"; count: number };

export interface WidgetMenuTarget {
  widget: DashboardWidget;
  title: string;
  place: number;
  anchor: HTMLElement;
  at: DOMRect;
}

export function WidgetMenu({
  target,
  open,
  size,
  charts,
  chart,
  otherBoards,
  onOpenChange,
  onResize,
  onChart,
}: {
  target: WidgetMenuTarget;
  open: boolean;
  size: WidgetSize;
  charts: readonly ChartChoice[];
  chart: ChartKind | undefined;
  otherBoards: OtherBoards;
  onOpenChange: (open: boolean) => void;
  onResize: (size: WidgetSize) => void;
  onChart: (kind: ChartKind) => void;
}) {
  const reach = reachText(otherBoards);

  const { left, top, width, height } = target.at;

  return (
    <DropdownMenu open={open} onOpenChange={(next) => onOpenChange(next)}>
      {/* WORKAROUND: a FrontX cell action is a plain button, so an empty trigger over that button places the menu. */}
      <DropdownMenuTrigger
        nativeButton={false}
        tabIndex={-1}
        aria-hidden
        aria-label={`More for ${target.title}`}
        render={
          <span
            className="pointer-events-none fixed"
            style={{ left, top, width, height }}
          />
        }
      />
      <DropdownMenuContent align="end" finalFocus={{ current: target.anchor }}>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>Size</DropdownMenuSubTrigger>
          <DropdownMenuSubContent>
            <DropdownMenuRadioGroup
              value={size}
              onValueChange={(next) => {
                const picked = WIDGET_SIZES.find(
                  (option) => option.value === next
                );
                if (picked) onResize(picked.value);
              }}
            >
              {WIDGET_SIZES.map(({ value, label }) => (
                <DropdownMenuRadioItem key={value} value={value} closeOnClick>
                  {label}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        {charts.length > 0 ? (
          <DropdownMenuSub>
            <DropdownMenuSubTrigger>Chart type</DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
              <DropdownMenuGroup>
                {reach ? <DropdownMenuLabel>{reach}</DropdownMenuLabel> : null}
                <DropdownMenuRadioGroup
                  value={chart ?? ""}
                  onValueChange={(next) => {
                    const picked = charts.find((one) => one.kind === next);
                    if (picked) onChart(picked.kind);
                  }}
                >
                  {charts.map((choice) => (
                    <DropdownMenuRadioItem
                      key={choice.kind}
                      value={choice.kind}
                      disabled={otherBoards.state === "checking"}
                      closeOnClick
                    >
                      {choice.label}
                    </DropdownMenuRadioItem>
                  ))}
                </DropdownMenuRadioGroup>
              </DropdownMenuGroup>
            </DropdownMenuSubContent>
          </DropdownMenuSub>
        ) : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function reachText(otherBoards: OtherBoards): string | undefined {
  switch (otherBoards.state) {
    case "checking":
      return "Checking other boards…";
    case "unknown":
      return "It may also change on other boards";
    case "known": {
      const { count } = otherBoards;
      if (count === 0) return undefined;
      return `Also changes it on ${count} other ${count === 1 ? "board" : "boards"}`;
    }
  }
}
