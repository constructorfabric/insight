import { createRouter } from "@tanstack/react-router";

import { AppBootSpinner } from "@/components/app-boot-spinner";
import { CONTENT_ID } from "@/lib/portal/content-scroll";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";
import { routeTree } from "./routeTree.gen";

export const router = createRouter({
  routeTree,
  defaultPreload: "intent",
  defaultPendingComponent: AppBootSpinner,
  defaultPendingMs: 200,
  scrollRestoration: true,
  scrollToTopSelectors: [`#${CONTENT_ID}`],
  // WORKAROUND: a repository name and an account key keep `/` so sanitize_return_to accepts the path.
  pathParamsAllowedCharacters: PATH_PARAMS_ALLOWED_CHARACTERS,
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }

  interface HistoryState {
    fromMenu?: boolean;
    listSort?: string;
  }
}
