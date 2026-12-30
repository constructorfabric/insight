import { useRouter } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";

export function LegacyTeamError() {
  const router = useRouter();
  return <LoadError onRetry={() => void router.invalidate()} />;
}
