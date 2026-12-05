import type { CSSProperties } from 'react';
import { Area, AreaChart } from 'recharts';
import { Badge, ChartContainer, ChartTooltip, Text, VisuallyHidden, type ChartConfig } from '@gears-frontx/ui-kit';
import { MinusIcon, TrendingDownIcon, TrendingUpIcon } from 'lucide-react';
import { intlLocaleOf, type RenderWidgetPayload, type ValueFormat } from '@gears-frontx/frontx-dashboard-root/contract';

import { formatShare, formatValue, nonFiniteProblemOf, percentOfShare, relativeChangeOf } from '../format';
import { isLaidOut, useElementSize } from '../chart/size';
import { PlotTooltipContent } from '../chart/tooltip';
import { SafeLink } from '../links';
import { DEFAULT_WIDGET_TEXTS, WidgetCannotBeShown, WidgetEmpty, type WidgetTexts } from '../states';
import type { MetricCardData, MetricCardRender } from '../types';
import styles from '../widgets.module.css';

const FILL = { '--chart-aspect-ratio': 'auto', blockSize: '100%', inlineSize: '100%' } as CSSProperties;

const SPARK_CONFIG: ChartConfig = { y: { color: 'var(--chart-5)' } };

/** The headline of a null value under `null_value: dash`. */
const DASH = '\u2014';

/** How the headline sits against `previous_value`: the direction, and the relative change when there is one. */
interface Trend {
  direction: 'up' | 'down' | 'flat';
  /** The relative percent `(value - previous_value) / |previous_value|`; null when no change is shown, or when it is beyond the largest number. */
  change: number | null;
}

/** The trend of a value against its previous one: no previous value shows no trend, a 0 one shows the direction alone. */
const trendOf = (value: number, previous: number | null | undefined): Trend | null => {
  if (previous === null || previous === undefined) return null;
  if (previous === 0) return { direction: value > 0 ? 'up' : value < 0 ? 'down' : 'flat', change: null };
  // An overflowing change keeps its sign (1 against 1e-320 rises), so the direction shows and the percent is left out.
  const change = relativeChangeOf(value, previous);
  return { direction: change > 0 ? 'up' : change < 0 ? 'down' : 'flat', change: Number.isFinite(change) ? change : null };
};

/** The icon of a direction; the name and the change carry the meaning, never the colour alone. */
const ICON: Record<Trend['direction'], typeof TrendingUpIcon> = { up: TrendingUpIcon, down: TrendingDownIcon, flat: MinusIcon };

/** The badge paint of a direction: an improvement is success, a worsening danger; `better` says which direction improves, and `neutral` that none does. */
const variantOf = (direction: Trend['direction'], better: MetricCardRender['better']): 'success' | 'danger' | 'secondary' => {
  if (direction === 'flat' || better === 'neutral') return 'secondary';
  return (direction === 'up') === (better !== 'lower') ? 'success' : 'danger';
};

/**
 * The direction icon with its accessible name (English, gears-frontx-templates#105), beside the change it stands for.
 * A `name` is the badge's hover title and the end of its accessible name, for a badge that shows no name beside it.
 */
function TrendBadge({ direction, change, better, texts, name }: { direction: Trend['direction']; change: string | null; better: MetricCardRender['better']; texts: WidgetTexts; name?: string }) {
  const Icon = ICON[direction];
  return (
    <Badge variant={variantOf(direction, better)} title={name}>
      <Icon role="img" aria-label={texts.trend[direction]} />
      {change}
      {name ? <VisuallyHidden> {name}</VisuallyHidden> : null}
    </Badge>
  );
}

/** A change as a signed percent: a plus before a rise, a minus before a fall, no sign on one that shows as 0%. */
function percentOf(change: number, locale: string): string {
  const shown = formatValue(Math.abs(change), { value_type: 'percent' }, locale);
  if (shown === formatValue(0, { value_type: 'percent' }, locale)) return shown;
  return change > 0 ? `+${shown}` : formatValue(change, { value_type: 'percent' }, locale);
}

/** The reference's name and value. */
function ReferenceName({ name, reference, valueFormat, locale }: { name: string; reference: number; valueFormat: ValueFormat | undefined; locale: string }) {
  return (
    <Text typography="meta" tone="muted" render={<span />}>
      {name} {formatValue(reference, valueFormat, locale)}
    </Text>
  );
}

/**
 * The comparison with `reference_value`: its name and value, and the difference of the headline from it, absolute
 * and, when the reference is not 0, in percent, painted by the same `better` rule as the trend. A part beyond the
 * largest number is left out (1.5e308 against -1.5e308 shows the percent alone), and with neither part no badge shows.
 */
function Reference({ value, reference, render, valueFormat, texts, locale }: {
  value: number;
  reference: number;
  render: MetricCardRender;
  valueFormat: ValueFormat | undefined;
  texts: WidgetTexts;
  locale: string;
}) {
  const name = render.reference_label ?? texts.metric.reference;
  const difference = value - reference;
  // Each part follows its own shown value: a sign only when it does not show as zero (1.4 against 1 with no decimals is `0 (+40%)`).
  const shown = formatValue(Math.abs(difference), valueFormat, locale);
  const absoluteZero = shown === formatValue(0, valueFormat, locale);
  const text = !Number.isFinite(difference) ? null : absoluteZero ? shown : difference > 0 ? `+${shown}` : formatValue(difference, valueFormat, locale);
  const change = reference === 0 ? Number.NaN : relativeChangeOf(value, reference);
  const percentText = Number.isFinite(change) ? percentOf(change, locale) : null;
  if (text === null && percentText === null) return <ReferenceName name={name} reference={reference} valueFormat={valueFormat} locale={locale} />;
  const percentZero = percentText === null || percentText === formatValue(0, { value_type: 'percent' }, locale);
  // Flat only when every shown part is zero (0.3 against 0.1 + 0.2); otherwise the direction of the raw difference,
  // read by comparing, as the difference itself can overflow.
  const direction: Trend['direction'] = (text === null || absoluteZero) && percentZero ? 'flat' : value > reference ? 'up' : 'down';
  const percent = percentText === null ? '' : text === null ? percentText : ` (${percentText})`;
  return (
    <>
      <ReferenceName name={name} reference={reference} valueFormat={valueFormat} locale={locale} />
      <Badge variant={variantOf(direction, render.better)}>
        <VisuallyHidden>{texts.metric.difference(name)}: </VisuallyHidden>
        {text}
        {percent}
      </Badge>
    </>
  );
}

function ReferenceChange({ value, reference, render, valueFormat, texts, locale }: {
  value: number;
  reference: number;
  render: MetricCardRender;
  valueFormat: ValueFormat | undefined;
  texts: WidgetTexts;
  locale: string;
}) {
  const points = valueFormat?.value_type === 'percent';
  const change = points ? percentOfShare(value - reference) : reference === 0 ? Number.NaN : relativeChangeOf(value, reference);
  const whole = new Intl.NumberFormat(intlLocaleOf(locale), { style: points ? 'decimal' : 'percent', maximumFractionDigits: 0, signDisplay: 'exceptZero' });
  const shown = Number.isFinite(change) ? (points ? whole.format(change) : formatShare(whole, change)) : null;
  const direction: Trend['direction'] = value === reference || shown === whole.format(0) ? 'flat' : value > reference ? 'up' : 'down';
  const text = shown !== null && points ? texts.metric.points(shown) : shown;
  const name = render.reference_label ?? texts.metric.reference;
  if (render.reference_display === 'badge') return <TrendBadge direction={direction} change={text} better={render.better} texts={texts} name={name} />;
  return (
    <>
      <TrendBadge direction={direction} change={text} better={render.better} texts={texts} />
      <Text typography="meta" tone="muted" render={<span />}>
        {name}
      </Text>
    </>
  );
}

/**
 * The `metric_card` widget: one headline value, an optional trend against `previous_value`, and an optional sparkline.
 * The cell's `label` and `container` are accepted like every widget takes them, but a card draws no overlay and its
 * numbers and words are its own text, so it uses neither.
 */
export function MetricCard({
  payload,
  locale = 'en',
  texts = DEFAULT_WIDGET_TEXTS,
}: {
  payload: RenderWidgetPayload<MetricCardRender, MetricCardData>;
  locale?: string;
  texts?: WidgetTexts;
  label?: string;
  container?: HTMLElement | ShadowRoot | null;
}) {
  const { render, data, value_format } = payload;
  // The sparkline is drawn only while the card is laid out (`isLaidOut`).
  const [measure, box] = useElementSize();
  if (!data) return <WidgetCannotBeShown texts={texts} problem="metric_card: no data" />;
  const nonFinite = nonFiniteProblemOf('metric_card', payload);
  if (nonFinite) return <WidgetCannotBeShown texts={texts} problem={nonFinite} />;
  const value = data.value ?? null;
  if (data.value === undefined || (value === null && render.null_value !== 'dash')) return <WidgetEmpty texts={texts} text={payload.empty_text} />;

  // The headline shows the unit word as its own piece, so the number is formatted without it.
  const unit = value_format?.value_type === 'number' ? value_format.unit_label : undefined;
  const numberFormat = value_format?.value_type === 'number' ? { ...value_format, unit_label: undefined } : value_format;
  const trend = value === null ? null : trendOf(value, data.previous_value);
  const reference = value !== null && typeof data.reference_value === 'number' ? data.reference_value : null;
  // One point per step; a single point draws no line.
  const labels = data.sparkline_labels;
  const steps = (data.sparkline ?? []).map((y, index) => ({ step: index, y, label: labels?.[index] }));
  const headline = (
    // The unit word is its own piece after an ordinary space: in a narrow card it wraps under the number, which stays whole.
    <Text typography="kpi" render={<strong />}>
      {value === null ? (
        <>
          <span aria-hidden="true">{DASH}</span>
          <VisuallyHidden>{texts.metric.noValue}</VisuallyHidden>
        </>
      ) : (
        formatValue(value, numberFormat, locale)
      )}
      {unit && value !== null ? (
        <>
          {' '}
          <span className={styles.metricUnit}>{unit}</span>
        </>
      ) : null}
    </Text>
  );
  const trendBadge = trend ? <TrendBadge direction={trend.direction} change={trend.change === null ? null : formatValue(trend.change, { value_type: 'percent' }, locale)} better={render.better} texts={texts} /> : null;
  const asChange = render.reference_display === 'change' || render.reference_display === 'badge';
  const comparison =
    value === null || reference === null ? null : asChange ? (
      <ReferenceChange value={value} reference={reference} render={render} valueFormat={value_format} texts={texts} locale={locale} />
    ) : (
      <Reference value={value} reference={reference} render={render} valueFormat={value_format} texts={texts} locale={locale} />
    );
  // Under change_position headline, the trend and a comparison read as a change follow the number on its own line.
  const besideNumber = render.change_position === 'headline' && (trendBadge || (asChange && comparison));
  const metaTrend = besideNumber ? null : trendBadge;
  const metaComparison = besideNumber && asChange ? null : comparison;
  const truncatedCaption = render.value_label_overflow === 'truncate';
  return (
    <div ref={measure} className={steps.length > 1 ? `${styles.metric} ${styles.metricSpark}` : styles.metric}>
      <div className={styles.metricHead}>
        {besideNumber ? (
          <div className={styles.metricHeadline}>
            {headline}
            {trendBadge}
            {asChange ? comparison : null}
          </div>
        ) : (
          headline
        )}
        {/* The trend, the caption and the reference share one line that wraps, so a low card keeps room for its foot. */}
        {metaTrend || render.value_label || metaComparison ? (
          <div className={truncatedCaption ? `${styles.metricMeta} ${styles.metricMetaTruncated}` : styles.metricMeta}>
            {metaTrend}
            {render.value_label ? (
              <Text
                typography="meta"
                tone="muted"
                render={<span />}
                className={truncatedCaption ? styles.metricCaptionTruncated : undefined}
                title={truncatedCaption ? render.value_label : undefined}
              >
                {render.value_label}
              </Text>
            ) : null}
            {metaComparison}
          </div>
        ) : null}
      </div>
      {steps.length > 1 && isLaidOut(box) ? (
        <ChartContainer config={SPARK_CONFIG} style={FILL} className={styles.spark}>
          <AreaChart data={steps} margin={{ top: 4, right: 0, bottom: 0, left: 0 }}>
            {labels ? (
              <ChartTooltip
                content={(props) => (
                  <PlotTooltipContent
                    {...props}
                    // A gap has no value, so it shows no tooltip.
                    payload={props.payload?.filter((item) => typeof item.value === 'number')}
                    labelFormatter={(_label, payload) => (payload?.[0]?.payload as { label?: string } | undefined)?.label}
                    formatter={(point) => <span className={styles.tooltipValue}>{formatValue(Number(point), value_format, locale)}</span>}
                  />
                )}
              />
            ) : null}
            {/* connectNulls off draws a null point as a gap, not a straight line through it. */}
            <Area dataKey="y" type="monotone" stroke="var(--color-y)" fill="var(--color-y)" fillOpacity={0.12} strokeWidth={2} connectNulls={false} isAnimationActive={false} />
          </AreaChart>
        </ChartContainer>
      ) : null}
      {render.link ? (
        <Text typography="meta" render={<p />} className={styles.cardFoot}>
          <SafeLink text={render.link.text} href={render.link.href} texts={texts} />
        </Text>
      ) : null}
    </div>
  );
}
