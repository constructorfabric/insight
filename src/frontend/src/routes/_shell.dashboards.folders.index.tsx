import { createFileRoute, redirect } from "@tanstack/react-router";

export const Route = createFileRoute("/_shell/dashboards/folders/")({
  beforeLoad: () => {
    throw redirect({ to: "/dashboards", replace: true });
  },
});
