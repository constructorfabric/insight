import { Outlet, createFileRoute, redirect } from "@tanstack/react-router";

import { NoAccessPage } from "@/components/portal/no-access-page";
import { isPersonId, normalizePersonId } from "@/lib/metrics/entity";

export const Route = createFileRoute("/_shell/people/$person")({
  beforeLoad: ({ params, location }) => {
    if (!isPersonId(params.person)) return;
    const person = normalizePersonId(params.person);
    if (person !== params.person) {
      throw redirect({ href: location.href.replace(params.person, person), replace: true });
    }
  },
  component: PersonLayout,
});

function PersonLayout() {
  const { person } = Route.useParams();
  if (!isPersonId(person)) return <NoAccessPage />;
  return <Outlet />;
}
