import { evidenceSelection } from "@/api/metric-drilldown-client";
import { useMetricEvidenceOptional } from "@/components/metric-evidence-context";
import { formatRange } from "@/lib/date-range-label";
import { formatMetricValue } from "@/lib/format";
import { finiteValue, type NormalizedMetricResult } from "@/lib/metrics/collection";

export function useOpenRecords(
  result: NormalizedMetricResult | undefined,
  entityId: string,
  personName: string,
): (() => void) | null {
  const evidence = useMetricEvidenceOptional();
  const value = result ? finiteValue(result, entityId) : null;
  const selection = result?.drilldown ? evidenceSelection(result.selection, entityId) : null;
  if (!result || value == null || !selection || !evidence) return null;

  return () =>
    evidence.openEvidenceTargets([{ selection, label: result.label }], {
      activeMetricKey: selection.metric_key,
      title: [
        result.label,
        personName,
        formatMetricValue(value, result.format, result.unit),
        formatRange(selection.period.from, selection.period.to),
      ].join(" · "),
    });
}
