import type { GridHeightClass, GridSizeClass } from '@gears-frontx/ui-kit';

/*
 * The dashboard and widget contract as TypeScript types. The bundle schemas in
 * ./gts are the normative definition; these types mirror them for the code of
 * the dashboard root and the widgets.
 */

// @cpt-dod:cpt-frontx-dashboard-dod-widget-contract-request:p1
/** A request the dashboard root sends to the product's API. */
export interface DashboardRequest {
  method: 'GET' | 'POST';
  /** An absolute same-origin path; the query string is part of it. */
  path: string;
  /** JSON body, only with POST. */
  body?: unknown;
  /** Query key (GET) or top-level body field (POST) to the name of the variable whose host value goes there. */
  variables?: Record<string, string>;
}

type DurationUnit = 'ms' | 's' | 'min' | 'h' | 'd';

/**
 * How a widget formats the numbers it shows. percent 0.25 means 25%. `decimals` is the exact number of fraction
 * digits; `unit_label` is a unit word after a number; `currency` is an ISO 4217 code. A `compound` duration shows its
 * two largest whole parts (52 h is 2d 4h), so it takes no `decimals`; with `compound_from` it shows that part and the
 * next one only (52 h from h is 52h); with `compound_max` no part is larger than that one (52 h up to h is 52h, and
 * 400 s is still 6m 40s).
 */
export type ValueFormat =
  | ({ decimals?: number } & (
      | { value_type: 'number'; unit_label?: string }
      | { value_type: 'percent' }
      | { value_type: 'duration'; unit: DurationUnit; compound?: false }
      | { value_type: 'currency'; currency: string }
    ))
  | { value_type: 'duration'; unit: DurationUnit; compound: true; compound_from?: Exclude<DurationUnit, 'ms'>; compound_max?: never; decimals?: never }
  | { value_type: 'duration'; unit: DurationUnit; compound: true; compound_max: Exclude<DurationUnit, 'ms'>; compound_from?: never; decimals?: never };

// @cpt-dod:cpt-frontx-dashboard-dod-widget-contract-base:p1
/** A widget instance as embedded in a cell: the widget base fields. A concrete widget type closes `render`, through its own render type or inline. */
export interface WidgetInstance {
  /** Combined anonymous id: the widget type chain followed by a lowercase UUID. */
  id: string;
  title?: string;
  /** A short text in a badge beside the cell's actions; without it the header shows the title alone. */
  description?: string;
  subtitle?: string;
  /** How the frame draws a title too long for one line: `wrap` (when absent) on as many lines as it needs; `truncate` on one line cut with an ellipsis. */
  title_overflow?: 'wrap' | 'truncate';
  render: Record<string, unknown>;
  /** Data widgets only. */
  value_format?: ValueFormat;
  /** Data widgets only: the text of the widget's empty state, in place of its own English one. */
  empty_text?: string;
  /** Data widgets only: the binding (ADR-0011). */
  data?: unknown;
}

// @cpt-dod:cpt-frontx-dashboard-dod-dashboard-model-type:p1
/** One cell of the layout: a size class and a height class of the ui-kit Grid, and the widget it renders. */
export interface DashboardCell {
  size: GridSizeClass;
  /** `low` when absent. */
  height?: GridHeightClass;
  /** `true` when absent; `false` draws the widget with no card, header or larger-view button. */
  frame?: boolean;
  widget: WidgetInstance;
  larger_view?: WidgetInstance;
}

export interface DashboardLayout {
  /** In reading and keyboard order. */
  cells: DashboardCell[];
  /** Lets spans move inside each size class's range to fill rows. `true` when absent. */
  flexible?: boolean;
}

export interface Dashboard {
  id: string;
  title: string;
  description?: string;
  requests?: Record<string, DashboardRequest>;
  layout: DashboardLayout;
}

/** The payload of the `render_widget` action: everything a widget gets. */
export interface RenderWidgetPayload<TRender = Record<string, unknown>, TData = unknown> {
  render: TRender;
  /** The widget instance's title: the widget's accessible name, in place of its own English default. */
  title?: string;
  value_format?: ValueFormat;
  /** The text of the widget's empty state; without it, the widget's own English text. */
  empty_text?: string;
  data?: TData;
}

/**
 * A mark a viewer picked in a chart whose render sets `drill_down` to `host`: the row of the chart's values table the
 * mark stands for, the row its data view would open.
 */
export interface PickedMark {
  /** The row of the values table: a category or x place, a slice, a tile, a heatmap cell, a stage, a spoke or a step. */
  row: number;
  /** The index of the delivered series when the mark is one series' own, as a bar or a scatter point is; absent for a whole row. */
  series?: number;
  /** The row's delivered values, in the order of the data view's columns. */
  values: (string | number | null)[];
}

export const DASHBOARD_TYPE_ID = 'gts.frontx.dashboard.dashboard.dashboard.v1~';
export const WIDGET_BASE_TYPE_ID = 'gts.frontx.dashboard.widget.widget.v1~';
export const REQUEST_TYPE_ID = 'gts.frontx.dashboard.widget.request.v1~';
export const DATA_WIDGET_TYPE_ID = 'gts.frontx.dashboard.widget.widget.v1~frontx.dashboard.widget.data_widget.v1~';
export const WIDGET_DATA_BASE_ID = 'gts.frontx.dashboard.widget_data.widget_data.v1~';
export const RENDER_WIDGET_ACTION_ID = 'gts.frontx.mfes.comm.action.v1~frontx.dashboard.mfe.render_widget.v1~';
/** The action a widget sends to the `widgets` domain when a viewer picks a mark of a chart whose `drill_down` is `host`. */
export const PICK_MARK_ACTION_ID = 'gts.frontx.mfes.comm.action.v1~frontx.dashboard.mfe.pick_mark.v1~';
export const WIDGET_EXT_TYPE_ID = 'gts.frontx.mfes.ext.extension.v1~frontx.dashboard.mfe.widget_ext.v1~';
export const WIDGETS_DOMAIN_ID = 'gts.frontx.mfes.ext.domain.v1~frontx.dashboard.mfe.widgets.v1';
export const ENTRY_MF_TYPE_ID = 'gts.frontx.mfes.mfe.entry.v1~frontx.mfes.mfe.entry_mf.v1~';
/** The FrontX theme and language shared properties the `widgets` domain shares; every widget entry requires both. */
export const THEME_PROPERTY_ID = 'gts.frontx.mfes.comm.shared_property.v1~frontx.mfes.comm.theme.v1~';
export const LANGUAGE_PROPERTY_ID = 'gts.frontx.mfes.comm.shared_property.v1~frontx.mfes.comm.language.v1~';

/** Host theme ids whose palette is dark; any other id maps to the kit's light scope. */
export const DARK_THEMES = new Set(['dark', 'dracula', 'dracula-large']);

/** The kit theme scope a host theme id draws in: the dashboard root and every widget share it. */
export const kitScopeOf = (theme: string | undefined): 'light' | 'dark' => (theme && DARK_THEMES.has(theme) ? 'dark' : 'light');

/**
 * The host language as every Intl constructor and the `lang` attribute take it: the dashboard frame and every widget
 * share it. The language property is a free string, so the host can deliver one that is not a BCP-47 tag ("pt_BR",
 * ""); Intl rejects it with a RangeError, so it falls back to `en`.
 */
export function intlLocaleOf(locale: string | undefined): string {
  try {
    return Intl.getCanonicalLocales(locale ?? 'en')[0] ?? 'en';
  } catch {
    return 'en';
  }
}

/** The served GTS file: the types and the instances (manifests, entries, dashboards) the root registers at runtime. */
export interface ServedFile {
  types: Record<string, unknown>[];
  instances: Record<string, unknown>[];
}

/** What a host answers to the dashboard request: one served file, or the file in parts, the base file first, then one part per widget bundle. */
export type ServedAnswer = ServedFile | ServedFile[];

/**
 * The step at which a cell or a larger view failed:
 * - `registration`: the widget instance, its type's traits or its render does not register.
 * - `mount`: the generated extension does not register or mount, for example because its widget bundle does not load.
 * - `request`: the data request failed, or the root refused to build or send it.
 * - `transform`: the transform does not parse or check, or it fails.
 * - `data`: the transform result is not an object, or it fails the widget's data type.
 * - `render_widget`: the widget refused `render_widget`, or did not take it in time.
 */
export type CellFailureKind = 'registration' | 'mount' | 'request' | 'transform' | 'data' | 'render_widget';

/** Why a cell or a larger view shows the cannot-be-shown state. */
export interface CellFailureReason {
  kind: CellFailureKind;
  /**
   * The text of the failure's console line, on one line, its control characters escaped. The root puts no variable
   * value of the host in it; it can quote the host's own error text and parts of the served file or of an answer.
   */
  message: string;
}
