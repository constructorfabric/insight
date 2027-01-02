import { useCallback } from "react";

import { useViewer } from "@/auth";
import { rememberPageChoice, usePagePath } from "@/lib/portal/portal-choices";
import { type PortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

type ChoiceValue = PortalSearch[keyof PortalSearch];

function storedText(value: ChoiceValue): string | undefined {
  if (value === undefined) return undefined;
  return Array.isArray(value) ? JSON.stringify(value) : String(value);
}

export function useSetPageChoice(): (
  choice: Partial<PortalSearch>,
  opts?: { replace?: boolean },
) => void {
  const { personId } = useViewer();
  const path = usePagePath();
  const setSearch = useSetPortalSearch();

  return useCallback(
    (choice, opts) => {
      for (const [key, value] of Object.entries(choice)) {
        rememberPageChoice(personId, path, key, storedText(value));
      }
      void setSearch(choice, { replace: opts?.replace ?? true });
    },
    [personId, path, setSearch],
  );
}
