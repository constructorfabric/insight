import {
  Button,
  Empty,
  EmptyActions,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@gears-frontx/ui-kit";

export function IdentitiesEmpty({
  icon,
  title,
  description,
  action,
}: {
  icon: React.ReactNode;
  title: string;
  description: string;
  action?: { label: string; run: () => void };
}) {
  return (
    <Empty className="w-full max-w-none flex-none rounded-lg border border-dashed border-border py-10">
      <EmptyHeader>
        <EmptyMedia variant="icon">{icon}</EmptyMedia>
        <EmptyTitle>{title}</EmptyTitle>
        <EmptyDescription>{description}</EmptyDescription>
      </EmptyHeader>
      {action ? (
        <EmptyActions>
          <Button type="button" variant="outline" size="sm" onClick={action.run}>
            {action.label}
          </Button>
        </EmptyActions>
      ) : null}
    </Empty>
  );
}
