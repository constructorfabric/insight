import type { PersonSummary } from "@/api/identity-client";
import { PersonFace } from "@/components/portal/person-cell";
import { Button, Item, ItemActions } from "@gears-frontx/ui-kit";
import { singlePress } from "@/lib/identities/single-press";

export function PersonSuggestion({
  person,
  note,
  action,
  primary,
  disabled,
  onDecide,
}: {
  person: PersonSummary;
  note?: string;
  action: string;
  primary: boolean;
  disabled: boolean;
  onDecide: () => void;
}) {
  return (
    <Item variant="outline" size="sm">
      <PersonFace person={person} note={note} />
      <ItemActions className="max-sm:basis-full max-sm:justify-end">
        <Button
          type="button"
          size="sm"
          variant={primary ? "default" : "outline"}
          disabled={disabled}
          {...singlePress(onDecide)}
        >
          {action}
        </Button>
      </ItemActions>
    </Item>
  );
}
