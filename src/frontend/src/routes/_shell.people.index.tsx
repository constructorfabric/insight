import { createFileRoute, redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";

export const Route = createFileRoute("/_shell/people/")({
  beforeLoad: () => {
    const person = getViewerPersonId();
    if (!person) throw redirect({ to: "/dashboards", search: true, replace: true });
    throw redirect({ to: "/people/$person", params: { person }, search: true, replace: true });
  },
});
