import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { columnKinds, metricShape } from "@/lib/alerts/shape";
import { datasetQuery, metricQuery } from "@/queries/custom";

export function useAlertMetric(metric: string) {
  const read = useQuery({ ...metricQuery(metric), enabled: metric !== "" });
  const definition = read.data?.definition;
  const dataset = definition?.dataset ?? "";
  const declared = useQuery({
    ...datasetQuery(dataset),
    enabled: dataset !== "",
  });
  const declaration = declared.data?.declaration;
  const typed =
    definition !== undefined && (dataset === "" || declaration !== undefined);
  const kinds = useMemo(
    () =>
      typed && definition
        ? new Map(columnKinds(definition, declaration))
        : undefined,
    [typed, definition, declaration]
  );

  const settled =
    read.isError ||
    (definition !== undefined &&
      (dataset === "" || declared.isSuccess || declared.isError));

  return {
    read,
    stored: read.data,
    definition,
    kinds,
    settled,
    manyRows: definition ? metricShape(definition).kind !== "one" : false,
  };
}

export type AlertMetric = ReturnType<typeof useAlertMetric>;
