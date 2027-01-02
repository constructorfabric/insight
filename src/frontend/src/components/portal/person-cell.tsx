import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { CopyValueButton } from "@/components/copy-value-button";
import {
  Avatar,
  AvatarFallback,
  Badge,
  Item,
  ItemContent,
  ItemDescription,
  ItemMedia,
  ItemTitle,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";
import { personDetail, personDisplayName, personName } from "@/lib/identities/person-display";
import { getInitials } from "@/lib/insight/get-initials";
import { cn } from "@/lib/utils";

const TERMINATED = "terminated";

export function PersonCell({
  person,
  className,
}: {
  person: PersonSummary;
  className?: string;
}) {
  const { t } = useTranslation();
  const resolved = personDisplayName(person);
  const named = resolved !== person.person_id;
  const name = named ? resolved : t("identities.person.unnamed");
  const detail = [person.email, person.username, person.job_title]
    .map((s) => s?.trim())
    .filter((s): s is string => Boolean(s) && s !== name)
    .join(" · ");

  return (
    <div className={cn("flex min-w-0 items-center gap-2", className)}>
      <Avatar>
        <AvatarFallback>{named ? getInitials(resolved) : "?"}</AvatarFallback>
      </Avatar>
      <div className="min-w-0">
        <div className="flex items-center gap-1.5">
          <span
            className={cn(
              "truncate text-sm font-medium",
              named || "text-muted-foreground italic",
            )}
          >
            {name}
          </span>
          <PersonMarks person={person} />
        </div>
        {detail ? (
          <div className="truncate text-xs text-muted-foreground">{detail}</div>
        ) : null}
        <div className="flex items-center gap-1">
          <span className="truncate font-mono text-xs text-muted-foreground select-text">
            {person.person_id}
          </span>
          <CopyValueButton
            value={person.person_id}
            title={t("identities.person.copy_id")}
            copyLabel={t("common.copy")}
            copiedLabel={t("common.copied")}
            errorMessage={t("common.copy_failed")}
          />
        </div>
      </div>
    </div>
  );
}

export function PersonMarks({
  person,
  insideButton = false,
}: {
  person: PersonSummary;
  insideButton?: boolean;
}) {
  const { t } = useTranslation();
  return (
    <>
      {person.provisional ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <Badge
                variant="outline"
                className="cursor-help"
                tabIndex={insideButton ? undefined : 0}
              />
            }
          >
            {t("identities.person.provisional")}
          </TooltipTrigger>
          <TooltipContent side="top">
            {t("identities.person.provisional_hint")}
          </TooltipContent>
        </Tooltip>
      ) : null}
      {person.status?.trim().toLowerCase() === TERMINATED ? (
        <Badge variant="secondary">
          {t("identities.person.terminated")}
        </Badge>
      ) : null}
    </>
  );
}

export function PersonInline({ person, mark }: { person: PersonSummary; mark?: React.ReactNode }) {
  const { t } = useTranslation();
  const name = personName(person);

  return (
    <span className="flex min-w-0 items-center gap-2">
      {mark ?? (
        <Avatar size="sm" aria-hidden>
          <AvatarFallback>{name ? getInitials(name) : "?"}</AvatarFallback>
        </Avatar>
      )}
      <span className="min-w-0 truncate">{name ?? t("identities.person.unnamed")}</span>
    </span>
  );
}

export function PersonFace({
  person,
  note,
  insideButton = false,
}: {
  person: PersonSummary;
  note?: string;
  insideButton?: boolean;
}) {
  const { t } = useTranslation();
  const name = personName(person);
  const detail = personDetail(person);

  return (
    <>
      <ItemMedia aria-hidden>
        <Avatar size="sm">
          <AvatarFallback>{name ? getInitials(name) : "?"}</AvatarFallback>
        </Avatar>
      </ItemMedia>
      <ItemContent>
        <ItemTitle className="min-h-5">
          {name ?? t("identities.person.unnamed")}
          <PersonMarks person={person} insideButton={insideButton} />
          {note ? <Badge variant="outline">{note}</Badge> : null}
        </ItemTitle>
        {detail ? (
          <ItemDescription lineClamp="none" className="truncate">
            {detail}
          </ItemDescription>
        ) : null}
      </ItemContent>
    </>
  );
}

export function PersonLine({ person }: { person: PersonSummary }) {
  return (
    <Item size="sm" className="min-w-0">
      <PersonFace person={person} />
    </Item>
  );
}
