import type {
  MetricDrilldownResponse,
  MetricEvidenceRecords,
} from "@/api/metric-drilldown-client";

export interface RecordsChoice {
  served: MetricEvidenceRecords;
  labels: Record<MetricEvidenceRecords, string>;
}

export function recordsChoice(
  page: MetricDrilldownResponse | undefined
): RecordsChoice | null {
  const labelOf = (key: string) =>
    page?.columns.find((column) => column.key === key)?.label;
  const served = page?.selection?.records;
  const counted = labelOf("numerator");
  const all = labelOf("denominator");
  if (served == null || counted == null || all == null) return null;

  return { served, labels: { counted, all } };
}

export function nothingCounted({ labels }: RecordsChoice): string {
  return `No record counts as “${labels.counted}”`;
}
