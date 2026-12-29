import type { LinkOptions } from "@tanstack/react-router";

import { useViewer } from "@/auth";
import type { PREVIEWED, PreviewedKind } from "@/lib/custom/catalogue-paths";
import { encodePathValue } from "@/lib/portal/path-value";
import { storedSearchForPath } from "@/lib/portal/portal-choices";

type DefinitionPage = (typeof PREVIEWED)[PreviewedKind] | "/dashboards/$name";

export function useDefinitionLink(to: DefinitionPage, id: string) {
  const { personId } = useViewer();
  const path = to.replace("$name", encodePathValue(id));

  return {
    to,
    params: { name: id },
    search: () => storedSearchForPath(path, personId),
  } satisfies LinkOptions;
}
