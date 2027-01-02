import {
  BarChart,
  Label,
  LabelList,
  usePlotArea,
  type LabelProps,
} from "recharts";

import { ChartBar } from "@/components/chart-series";
import type { MetricResult, SeriesColor, Target } from "@/api/custom-client";
import { drawnSeries, pointClick } from "@/components/custom/chart-data";
import {
  compactNumber,
  labelStep,
  unitFor,
} from "@/components/custom/chart-format";
import {
  ChartFrame,
  ChartLegend,
  ChartLegendContent,
  SeriesAxes,
  TargetLine,
} from "@/components/custom/chart-frame";

export interface CustomBarChartProps {
  result: MetricResult;
  x: string;
  y: string;
  series?: string;
  labels?: boolean;
  horizontal?: boolean;
  stack?: "percent";
  target?: Target;
  colors?: Record<string, SeriesColor>;
  fillHeight?: boolean;
  onPointClick?: () => void;
}

function ThinnedLabel({
  longest,
  rows,
  horizontal,
  ...props
}: LabelProps & { longest: number; rows: number; horizontal: boolean }) {
  const plot = usePlotArea();
  const band =
    plot && rows > 0 ? (horizontal ? plot.height : plot.width) / rows : 0;
  if (Number(props.index) % labelStep(longest, band, horizontal) !== 0) {
    return null;
  }

  return <Label {...props} content={undefined} />;
}

export function CustomBarChart({
  result,
  x,
  y,
  series,
  labels = false,
  horizontal = false,
  stack,
  target,
  colors,
  fillHeight,
  onPointClick,
}: CustomBarChartProps) {
  const unit = unitFor(result, y);
  const {
    rows: data,
    series: segments,
    config,
    stacked,
  } = drawnSeries(result, x, y, series, { colors });
  const share = stacked !== null && stack === "percent";
  // WORKAROUND: a Recharts label wraps at a space to the bar's width, so a duration keeps no-break spaces.
  const labelText = (value: unknown) =>
    compactNumber(value, unit).replaceAll(" ", " ");
  const longest = data.reduce(
    (most, point) =>
      Math.max(most, labelText(point[stacked ? stacked.total : y]).length),
    0
  );

  return (
    <ChartFrame
      config={config}
      testId="custom-bar-chart"
      fillHeight={fillHeight}
    >
      <BarChart
        data={data}
        layout={horizontal ? "vertical" : "horizontal"}
        stackOffset={share ? "expand" : undefined}
        margin={{
          top: labels && !horizontal ? 20 : 8,
          right: labels && horizontal ? 40 : 12,
          left: 0,
          bottom: 0,
        }}
        onClick={pointClick(onPointClick)}
        className={onPointClick ? "cursor-pointer" : undefined}
      >
        <SeriesAxes
          x={x}
          categories={data.map((point) => point[x])}
          unit={unit}
          horizontal={horizontal}
          share={share}
        />
        {stacked && (
          <ChartLegend
            content={<ChartLegendContent className="flex-wrap gap-y-1" />}
            itemSorter={null}
          />
        )}
        {segments.map(({ key, label }) => (
          <ChartBar
            key={key}
            dataKey={key}
            name={label}
            fill={`var(--color-${key})`}
            stackId={stacked ? "stack" : undefined}
            radius={stacked ? 0 : horizontal ? [0, 3, 3, 0] : undefined}
          >
            {labels && (
              <LabelList
                {...(stacked
                  ? {
                      valueAccessor: (entry: {
                        payload: Record<string, unknown>;
                      }) =>
                        entry.payload[stacked.top] === key
                          ? (entry.payload[stacked.total] as number)
                          : undefined,
                    }
                  : { dataKey: y })}
                position={horizontal ? "right" : "top"}
                className="fill-foreground"
                fontSize={11}
                formatter={labelText}
                content={
                  <ThinnedLabel
                    longest={longest}
                    rows={data.length}
                    horizontal={horizontal}
                  />
                }
              />
            )}
          </ChartBar>
        ))}
        <TargetLine target={target} horizontal={horizontal} share={share} />
      </BarChart>
    </ChartFrame>
  );
}
