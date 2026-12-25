import { EmployeesView } from "@/components/portal/employees-view";
import { MetricsView } from "@/components/portal/metrics-view";
import { TeamStateView } from "@/components/portal/team-state-view";
import { ComingSoon } from "@/components/widgets/coming-soon";

export function PeopleView({
  item,
}: {
  person?: string;
  item: string | null;
}) {
  if (item === "median-by-role") {
    return (
      <Pending label="Medians by role — not built yet" />
    );
  }
  if (item === "employees") {
    return <EmployeesView />;
  }
  if (item === "metrics" || item === "over-time") {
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
