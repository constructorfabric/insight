import {
  useMutation,
  useQuery,
  type UseQueryResult,
} from "@tanstack/react-query";

import {
  explainMetric,
  getAiConfig,
  getAiCredentialStatus,
  type AiConfig,
  type AiCredentialStatus,
  type MetricSnapshot,
} from "@/api/ai-client";
import { useIsAdmin } from "@/queries/identity-me";

const CONFIG_KEY = ["ai", "config"] as const;
const CREDENTIAL_KEY = ["ai", "credentials"] as const;

export function useAiConfig(): UseQueryResult<AiConfig> {
  return useQuery({
    queryKey: CONFIG_KEY,
    queryFn: getAiConfig,
    staleTime: Number.POSITIVE_INFINITY,
  });
}

export function useAiCredentialStatus(
  enabled: boolean
): UseQueryResult<AiCredentialStatus> {
  return useQuery({
    queryKey: CREDENTIAL_KEY,
    queryFn: getAiCredentialStatus,
    enabled,
  });
}

export function useAiAvailable(): { featureOn: boolean; hasKey: boolean } {
  const config = useAiConfig();
  const { isAdmin } = useIsAdmin();
  const featureOn = config.data?.enabled === true;
  const standKey = config.data?.stand_key === true;
  const credential = useAiCredentialStatus(featureOn && !standKey);
  const mayAsk = config.data?.admin_only !== true || isAdmin;

  return {
    featureOn,
    hasKey: mayAsk && (standKey || credential.data?.configured === true),
  };
}

export function useExplainMetric() {
  return useMutation({
    mutationFn: (snapshot: MetricSnapshot) => explainMetric(snapshot),
  });
}
