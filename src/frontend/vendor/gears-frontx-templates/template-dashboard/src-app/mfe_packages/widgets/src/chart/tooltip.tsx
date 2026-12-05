import type { ComponentProps } from 'react';
import { usePlotArea } from 'recharts';
import { ChartTooltipContent } from '@gears-frontx/ui-kit';

/**
 * The kit's tooltip content, never wider than the chart's plot. Recharts keeps a tooltip inside the plot only while
 * the tooltip fits there: a wider one, such as one that names a long category, runs past the chart's edge, where it
 * is cut and makes its cell scroll.
 */
export function PlotTooltipContent(props: ComponentProps<typeof ChartTooltipContent>) {
  const plot = usePlotArea();
  if (!plot) return <ChartTooltipContent {...props} />;
  // WORKAROUND: the kit gives the content a floor of 8rem, which would win over a narrower bound.
  return <ChartTooltipContent {...props} style={{ ...props.style, maxInlineSize: plot.width, minInlineSize: `min(8rem, ${plot.width}px)` }} />;
}
