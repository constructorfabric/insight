import type {
  MetricEvidenceColumn,
  MetricEvidenceRow,
  MetricEvidenceSort,
} from "@/api/metric-drilldown-client";

interface WidgetBase {
  metric: string;
  title?: string;
  description?: string;
  detail?: string | string[] | null;
}

export type TableColumn =
  | string
  | { column: string; show: "sparkline" }
  | { column: string; show: "progress"; of: string | number };

export interface TableWidget extends WidgetBase {
  type: "table";
  columns: TableColumn[];
  row_numbers?: boolean;
}

export interface Target {
  value: number;
  label?: string;
}

// INVARIANT: the service refuses a list of y columns beside a series, and a comparison beside either.
export type Plotted =
  | { y: string; series?: undefined; compare?: boolean }
  | { y: string; series: string; compare?: false }
  | { y: string[]; series?: undefined; compare?: false };

interface ChartBase extends WidgetBase {
  x: string;
  labels?: boolean;
  target?: Target;
}

export type SeriesWidget = ChartBase & { type: "line" | "area" } & Plotted;

export type SeriesTone = "success" | "danger" | "warning" | "info" | "neutral";

export type SeriesColor = SeriesTone | `#${string}`;

export type BarWidget = ChartBase & {
  type: "bar";
  horizontal?: boolean;
  stack?: "percent";
  colors?: Record<string, SeriesColor>;
} & Plotted;

export type Better = "higher" | "lower" | "neutral";

export interface StatWidget extends WidgetBase {
  type: "stat";
  value: string;
  label?: string;
  value_of?: "range" | "last_period";
  compare?: { better?: Better };
  sparkline?: boolean;
}

export interface PieWidget extends WidgetBase {
  type: "pie";
  label: string;
  value: string;
  labels?: boolean;
}

export interface HeatmapWidget extends WidgetBase {
  type: "heatmap";
  x: string;
  y?: string;
  value: string;
  labels?: boolean;
}

export interface FunnelWidget extends WidgetBase {
  type: "funnel";
  stages: string[];
  labels?: boolean;
}

export interface TreemapWidget extends WidgetBase {
  type: "treemap";
  label: string;
  value: string;
  group?: string;
}

export interface ScatterWidget extends WidgetBase {
  type: "scatter";
  x: string;
  y: string;
  size?: string;
  series?: string;
  label?: string;
}

export type Widget =
  | TableWidget
  | SeriesWidget
  | BarWidget
  | StatWidget
  | PieWidget
  | HeatmapWidget
  | FunnelWidget
  | TreemapWidget
  | ScatterWidget;

export interface MetricRead {
  field?: string;
  column?: string;
  json?: string;
}

export interface MetricDefinition {
  dataset?: string;
  table?: string;
  database?: string;
  time?: MetricRead;
  max_range?: string;
  fields: (MetricRead & {
    type: string;
    agg?: string;
    p?: number;
    as_name: string;
    divide?: [string, string];
  })[];
  group_by?: string[];
  filters?: (MetricRead & {
    type: string;
    op: string;
    value: unknown;
  })[];
  order_by?: { field: string; direction?: "asc" | "desc" };
  limit?: number;
}

export interface EffectiveClock {
  field: string;
  from: "metric" | "dataset";
}

export interface Listed {
  id: string;
  name: string;
}

export interface MetricListed extends Listed {
  updated_at: string;
  body: MetricDefinition;
}

export interface WidgetListed extends Listed {
  updated_at: string;
  body: Widget;
  metric_name: string | null;
}

export interface DatasetListed extends Listed {
  title: string | null;
  fields: number;
  updated_at: string;
}

export type DashboardAccess = "owner" | "editor" | "viewer" | "ownerless";

export type FolderAccess = "owner" | "editor" | "viewer" | "ownerless";

export type DashboardVisibility = "private" | "people" | "everyone";

export interface DashboardListed extends Listed {
  owner_person_id: string | null;
  owner_name?: string | null;
  access: DashboardAccess;
  updated_at?: string;
  visibility?: DashboardVisibility;
  title?: string | null;
  tags?: string[];
}

export interface ListedPage<T extends Listed = Listed> {
  items: T[];
  total: number;
}

export interface DefinitionResponse<T> {
  id: string;
  name: string;
  body: T;
  clock?: EffectiveClock;
  tags?: string[];
  updated_at?: string;
  access?: DashboardAccess;
}

export interface DashboardResponse extends DefinitionResponse<Dashboard> {
  owner_person_id: string | null;
  owner_name?: string | null;
  access: DashboardAccess;
  visibility?: DashboardVisibility;
  folders?: Folder[];
  carries?: boolean;
}

export interface DashboardRead {
  name: string;
  body: Dashboard;
  tags: string[];
  updatedAt?: string;
  ownerPersonId: string | null;
  ownerName: string | null;
  access: DashboardAccess;
  visibility: DashboardVisibility | null;
  folders: Folder[];
  carries: boolean;
}

export interface DashboardWidget {
  id: string;
  name: string;
  body: Widget;
  clock?: EffectiveClock | null;
  detail_windowed?: boolean;
  percents?: string[];
  units?: Partial<Record<string, DurationUnit>>;
  labels?: Partial<Record<string, string>>;
  currencies?: Partial<Record<string, string>>;
  records?: boolean;
  top?: MetricTop;
  orders_by_measure?: boolean;
  grain?: "hour" | "day" | "week" | "month";
  groups?: string[];
  series_names?: SeriesNames;
}

export interface MetricTop {
  column: string;
  by: string;
  other?: string;
}

export interface SeriesNames {
  values: string[];
  previous?: string;
}

export type GrantLevel = "viewer" | "editor";

export type Grantee = string;

export interface Grant {
  grantee: Grantee;
  level: GrantLevel;
  granted_by: string;
  created_at: string;
}

export interface OrphanedDashboard extends Listed {
  owner_person_id: string;
  updated_at: string;
}

export interface OrphanedFolder extends Listed {
  owner_person_id: string;
  updated_at: string;
}

export interface TagSummary {
  name: string;
  dashboards: number;
}

export interface TagList {
  tags: TagSummary[];
}

export interface Folder {
  id: string;
  name: string;
}

export interface FolderSummary extends Folder {
  owner_person_id: string | null;
  access: FolderAccess;
  dashboards: number;
}

export interface FolderList {
  folders: FolderSummary[];
  unfiled: number;
}

export interface PinList {
  pins: Listed[];
}

export type FolderFilter = string;

export interface StoredMetric {
  name: string;
  definition: MetricDefinition;
  clock?: EffectiveClock;
}

export interface StoredWidget {
  name: string;
  widget: Widget;
}

export type FieldType = "string" | "int" | "float" | "bool" | "datetime";

export type FieldRole = "dimension" | "measurable" | "time";

export interface DeclaredField {
  name: string;
  path: string;
  type: FieldType;
  role?: FieldRole;
  description?: string;
  absent_value?: string;
  person?: "email" | "id";
  default_clock?: boolean;
}

export interface DatasetDeclaration {
  title: string;
  description?: string;
  fields: DeclaredField[];
  row_identity?: string[];
}

export interface Dataset {
  name: string;
  declaration: DatasetDeclaration;
}

export interface DatasetRecord {
  id: string;
  received_at: string;
  raw_data: unknown;
}

export interface Holder extends Listed {
  kind: "metrics" | "widgets" | "dashboards";
}

export interface Dependents {
  holders: Holder[];
  hidden: number;
}

export interface RecordPage {
  limit?: number;
  offset?: number;
  orderBy?: string;
  descending?: boolean;
}

export interface DatasetRecords {
  records: DatasetRecord[];
  total: number;
  limit: number;
}

export type DurationUnit = "ms" | "s" | "min" | "h" | "d";

export interface RunPeriod {
  start: string;
  end: string;
  complete: boolean;
  row: number | null;
}

export interface RunPeriodRows {
  start: string;
  end: string;
  complete: boolean;
  rows: number[];
}

export interface MetricResult {
  columns: string[];
  rows: unknown[][];
  percents?: string[];
  units?: Partial<Record<string, DurationUnit>>;
  periods?: RunPeriod[];
  period_rows?: RunPeriodRows[];
  reached_limit?: boolean;
}

export type DrilldownSort = MetricEvidenceSort;

export type DrilldownPoint = Partial<
  Record<"x" | "y" | "label" | "group" | "series", unknown>
>;

export interface DrilldownRequest {
  range?: string;
  bucket?: boolean;
  sort?: DrilldownSort;
  limit?: number;
  cursor?: string;
  point?: DrilldownPoint;
}

export interface DrilldownColumn extends MetricEvidenceColumn {
  sortable: boolean;
  percent: boolean;
  unit?: DurationUnit | null;
  exact: boolean;
  currency?: string;
  day?: boolean;
}

export type DrilldownRow = Pick<MetricEvidenceRow, "values"> & {
  link?: string;
};

export interface DrilldownPage {
  selection: {
    metric: string;
    range?: string;
    bucket?: boolean;
    sort: DrilldownSort;
    point?: DrilldownPoint;
  };
  columns: DrilldownColumn[];
  rows: DrilldownRow[];
  next_cursor: string | null;
}

export type WidgetSize = "small" | "medium" | "large";

export type DashboardItem =
  | { widget: string; size?: WidgetSize }
  | { heading: string }
  | { text: string };

export interface Dashboard {
  title: string;
  items?: DashboardItem[];
  widgets?: string[];
  time_ranges?: string[];
  default_range?: string;
}

export interface ChatCreated {
  metric?: Listed | null;
  widgets: Listed[];
  dashboard?: Listed | null;
}

export interface ChatTurn {
  role: "user" | "assistant";
  content: string;
}

export interface ChatReply {
  reply: string;
  result?: MetricResult;
  created?: ChatCreated;
  updated?: ChatCreated;
}
