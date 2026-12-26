import { EmployeesView } from "@/components/portal/employees-view";
import { MetricsView } from "@/components/portal/metrics-view";
import { TeamStateView } from "@/components/portal/team-state-view";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { isMetricsViewItem } from "@/lib/portal/nav-model";

export function PeopleView({ item }: { item: string | null }) {
  if (item === "median-by-role") {
    return (
      <Pending label="Medians by role — not built yet" />
    );
  }
  if (item === "employees") {
    return <EmployeesView />;
  }
  if (isMetricsViewItem(item)) {
    return <MetricsView />;
  }
  return <TeamStateView />;
}

function Pending({ label }: { label: string }) {
  return (
    <div className="mx-auto w-full max-w-md p-8">
      <ComingSoon variant="card" state="empty" label={label} />
    </div>
  );
}
