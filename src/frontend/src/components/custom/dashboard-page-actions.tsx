import { Link, useNavigate } from "@tanstack/react-router";
import { Pencil } from "lucide-react";

import type { DashboardAccess } from "@/api/custom-client";
import { DashboardMenu } from "@/components/custom/dashboard-menu";
import { Button } from "@gears-frontx/ui-kit";
import { dashboardAllows } from "@/lib/custom/dashboard-access";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export function DashboardPageActions({
  id,
  name,
  title,
  access,
  ownerPersonId,
  carries,
}: {
  id: string;
  name: string;
  title: string;
  access: DashboardAccess;
  ownerPersonId: string | null;
  carries: boolean;
}) {
  const navigate = useNavigate();
  const allows = dashboardAllows(access);
  const showPlanned = usePortalShowPlanned();

  return (
    <span className="flex shrink-0 items-center gap-1">
      {allows.edit ? (
        <Button
          size="sm"
          icon={<Pencil />}
          aria-label={`Edit ${name}`}
          nativeButton={false}
          render={
            <Link
              to="/dashboards/edit/$kind/$name"
              params={{ kind: "dashboards", name: id }}
              search
            />
          }
        >
          Edit
        </Button>
      ) : null}
      <DashboardMenu
        id={id}
        name={name}
        title={title}
        access={access}
        share={allows.share && carries ? { ownerPersonId } : undefined}
        planned={showPlanned}
        onDuplicated={(copy) =>
          void navigate({ to: "/dashboards/$name", params: { name: copy }, search: true })
        }
        onDeleted={() => void navigate({ to: "/dashboards", search: true })}
      />
    </span>
  );
}
