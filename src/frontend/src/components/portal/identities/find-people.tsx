import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { SectionLabel } from "@/components/portal/identities/panel-parts";
import { PersonFace } from "@/components/portal/person-cell";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { Button, Item, ItemGroup } from "@gears-frontx/ui-kit";
import { normalizePersonId } from "@/lib/metrics/entity";

const PEOPLE_PREVIEW = 5;

interface PeopleList {
  isPending: boolean;
  isError: boolean;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  fetchNextPage: () => unknown;
  refetch: () => unknown;
}

export function FindPeople({
  people,
  list,
  query,
  opened,
  onOpen,
}: {
  people: readonly PersonSummary[];
  list: PeopleList;
  query: string;
  opened: string | null;
  onOpen: (person: PersonSummary) => void;
}) {
  const { t } = useTranslation();
  const rows = useRef<HTMLDivElement>(null);
  const revealAt = useRef<number | null>(null);
  const [allFor, setAllFor] = useState<string | null>(null);

  const openedAt = people.findIndex((person) => normalizePersonId(person.person_id) === opened);
  const shown = allFor === query ? people : people.slice(0, Math.max(PEOPLE_PREVIEW, openedAt + 1));
  const more = shown.length < people.length || list.hasNextPage;

  const openedShown = openedAt >= 0;
  useEffect(() => {
    if (!openedShown) return;
    rows.current?.querySelector('[aria-current="true"]')?.scrollIntoView({ block: "nearest" });
  }, [opened, openedShown]);

  useEffect(() => {
    const at = revealAt.current;
    const revealed = at === null ? undefined : rows.current?.querySelectorAll("button")[at];
    if (!revealed) return;
    revealAt.current = null;
    revealed.focus();
  });

  const showMore = () => {
    revealAt.current = shown.length;
    setAllFor(query);
    if (shown.length === people.length) void list.fetchNextPage();
  };

  if (list.isError) {
    return (
      <ComingSoon
        variant="row"
        state="error"
        label={t("identities.people.failed")}
        onRetry={() => void list.refetch()}
      />
    );
  }
  if (list.isPending) return <CenteredSpinner className="min-h-16 shrink-0" />;
  if (people.length === 0) return null;

  return (
    <section className="flex shrink-0 flex-col gap-2">
      <SectionLabel>
        <h2>{t("identities.people.list")}</h2>
      </SectionLabel>
      <ItemGroup
        ref={rows}
        aria-label={t("identities.people.list")}
        className="gap-0"
      >
        {shown.map((person) => (
          <Item
            key={person.person_id}
            size="xs"
            className="px-4 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
            render={
              <button
                type="button"
                aria-haspopup="dialog"
                aria-current={normalizePersonId(person.person_id) === opened ? "true" : undefined}
                onClick={() => onOpen(person)}
              />
            }
          >
            <PersonFace person={person} insideButton />
          </Item>
        ))}
      </ItemGroup>
      {more ? (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="-ms-3 self-start"
          disabled={list.isFetchingNextPage}
          onClick={showMore}
        >
          {t(list.isFetchingNextPage ? "identities.list.loading_more" : "identities.find.more_people")}
        </Button>
      ) : null}
    </section>
  );
}
