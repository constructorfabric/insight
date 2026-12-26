import { Link } from "@tanstack/react-router";
import { useQuery } from "@tanstack/react-query";

import type { DefinitionKind, Holder } from "@/api/custom-client";
import { refusal } from "@/components/custom/refusal";
import { Card, CardContent, CardHeader, CardTitle } from "@gears-frontx/ui-kit";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { hiddenHolders } from "@/lib/custom/hidden-holders";
import { dependentsQuery } from "@/queries/custom";
import { searchForOtherTable } from "@/lib/portal/portal-page-search";
import { TEXT_BODY } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const PAGE: Record<Holder["kind"], string> = {
  metrics: "/dashboards/metrics/$name",
  widgets: "/dashboards/widgets/$name",
  dashboards: "/dashboards/$name",
};

export function HeldBy({
  kind,
  id,
  title = "Used by",
  empty = "Nothing draws it yet.",
}: {
  kind: DefinitionKind;
  id: string;
  title?: string;
  empty?: string;
}) {
  const held = useQuery(dependentsQuery(kind, id));

  return (
    <Held
      title={title}
      empty={empty}
      pending={held.isPending}
      error={held.error}
      holders={held.data?.holders}
      hidden={held.data?.hidden ?? 0}
    />
  );
}

export function Held({
  title,
  empty,
  pending,
  error,
  holders,
  hidden = 0,
}: {
  title: string;
  empty: string;
  pending: boolean;
  error: unknown;
  holders: Holder[] | undefined;
  hidden?: number;
}) {
  const unseen = hiddenHolders(hidden, holders?.length ?? 0);

  return (
    <Card>
      <CardHeader>
        <CardTitle>{title}</CardTitle>
      </CardHeader>
      <CardContent>
        {pending ? (
          <CenteredSpinner className="min-h-16" />
        ) : error ? (
          <p role="alert" className={cn(TEXT_BODY, "text-destructive")}>
            {refusal(error, "Couldn't read what uses it.")}
          </p>
        ) : (!holders || holders.length === 0) && !unseen ? (
          <p className={cn(TEXT_BODY, "text-muted-foreground")}>{empty}</p>
        ) : (
          <ul className="flex flex-col gap-1">
            {holders?.map((holder) => (
              <li key={`${holder.kind}/${holder.id}`} className={TEXT_BODY}>
                <Link
                  to={PAGE[holder.kind]}
                  params={{ name: holder.id }}
                  search={searchForOtherTable}
                  className="underline decoration-dotted underline-offset-4"
                >
                  {holder.name}
                </Link>{" "}
                <span className="text-muted-foreground">{holder.kind}</span>
              </li>
            ))}
            {unseen ? (
              <li className={cn(TEXT_BODY, "text-muted-foreground")}>
                {unseen}
              </li>
            ) : null}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}
