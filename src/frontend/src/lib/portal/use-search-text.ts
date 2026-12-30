import { useRef, useState } from "react";

import { useViewer } from "@/auth";
import { rememberVisitSearch, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

export function useSearchText(key: "q" | "find"): [string, (value: string) => void] {
  const { personId } = useViewer();
  const path = usePagePath();
  const inUrl = usePortalSearch()[key] ?? "";
  const setSearch = useSetPortalSearch();
  // WORKAROUND: the router commits the URL after the input event, and a late value moves the caret to the end.
  const [typed, setTyped] = useState<string | null>(null);
  const latest = useRef(0);

  const setText = (value: string) => {
    const edit = ++latest.current;
    setTyped(value);
    rememberVisitSearch(personId, path, value);
    void setSearch({ [key]: value || undefined }, { replace: true }).then(() => {
      if (latest.current === edit) setTyped(null);
    });
  };

  return [typed ?? inUrl, setText];
}
