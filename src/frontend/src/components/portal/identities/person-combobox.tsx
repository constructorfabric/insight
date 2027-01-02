import { X } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { PersonSummary } from "@/api/identity-client";
import { PersonFace, PersonInline } from "@/components/portal/person-cell";
import {
  Badge,
  Combobox,
  ComboboxContent,
  ComboboxEmpty,
  ComboboxGroup,
  ComboboxInput,
  ComboboxItem,
  ComboboxLabel,
  ComboboxList,
  ComboboxSeparator,
  ComboboxTrigger,
  InputGroupButton,
} from "@gears-frontx/ui-kit";
import { useAutoLoadOnScroll } from "@/hooks/use-auto-load-on-scroll";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { samePerson, type SuggestedMatch } from "@/lib/identities/match-rows";
import { personName } from "@/lib/identities/person-display";
import { searchListState } from "@/lib/identities/search-list";
import { cn } from "@/lib/utils";
import {
  listsAnyone,
  MAX_SEARCH_CHARS,
  SEARCH_DEBOUNCE_MS,
  usePersonList,
} from "@/queries/identity-resolution";

interface PersonGroup {
  value: "holds" | "has_email" | "suggested" | "found";
  items: PersonSummary[];
}

const GROUP_LABEL = {
  holds: "identities.picker.holds",
  has_email: "identities.account.has_email",
  suggested: "identities.review.suggested",
  found: null,
} as const satisfies Record<PersonGroup["value"], string | null>;

function Placeholder({ text, short }: { text: string; short?: string }) {
  const box = useRef<HTMLSpanElement>(null);
  const [fits, setFits] = useState(true);

  useLayoutEffect(() => {
    const element = box.current;
    if (!element || !short) return;
    const fit = () => setFits(element.scrollWidth <= element.clientWidth);

    fit();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    return () => observer.disconnect();
  }, [text, short]);

  if (!short || fits) {
    return (
      <span ref={box} className="block truncate">
        {text}
      </span>
    );
  }
  // INVARIANT: the full text stays in the flow, unseen, so the box can tell when it fits again.
  return (
    <span ref={box} className="relative block overflow-hidden whitespace-nowrap">
      <span aria-hidden className="invisible">
        {text}
      </span>
      <span className="absolute inset-0 truncate">{short}</span>
    </span>
  );
}

function pickerEmptyKey(state: { stale: boolean; failed: boolean; noMatches: boolean; loading: boolean; asked: boolean }) {
  if (state.stale) return "identities.picker.loading_more";
  if (state.failed) return "identities.picker.failed";
  if (state.noMatches) return "identities.picker.no_matches";
  if (state.loading) return "identities.picker.loading_more";
  if (!state.asked) return "identities.picker.hint";
  return null;
}

interface PopupProps {
  inline?: false;
  value: PersonSummary | null;
  label: string;
  placeholder: string;
  shortPlaceholder?: string;
  offered?: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRevert?: () => void;
  triggerProps?: Record<string, string>;
}

interface InlineProps {
  inline: true;
  hint?: string;
}

// WORKAROUND: Base UI 1.6 types the root's autoHighlight as a boolean, yet honours "always", which highlights the first result once a search answers.
const HIGHLIGHT_FIRST = "always" as unknown as boolean;

export function PersonCombobox({
  suggested: suggestions,
  exclude = [],
  accounts = 1,
  onPick,
  ...shown
}: {
  suggested: readonly SuggestedMatch[];
  exclude?: readonly PersonSummary[];
  accounts?: number;
  onPick: (person: PersonSummary) => void;
} & (PopupProps | InlineProps)) {
  const { t } = useTranslation();
  const open = shown.inline === true || shown.open;
  const [typed, setTyped] = useState("");
  const debounced = useDebouncedValue(typed, SEARCH_DEBOUNCE_MS);
  const term = open ? debounced : "";
  const asked = listsAnyone(term, "match");
  const list = usePersonList(term, "match");

  const included = (person: PersonSummary) => !exclude.some((each) => samePerson(each, person));
  const shownSuggestions = asked ? [] : suggestions.filter(({ person }) => included(person));
  const found = asked ? (list.data?.pages ?? []).flatMap((page) => page.items).filter(included) : [];
  const groups: PersonGroup[] = [
    {
      value: "holds" as const,
      items: shownSuggestions.flatMap(({ person, holds }) => (holds ? [person] : [])),
    },
    {
      value: "has_email" as const,
      items: shownSuggestions.flatMap(({ person, hasEmail, holds }) => (hasEmail && !holds ? [person] : [])),
    },
    {
      value: "suggested" as const,
      items: shownSuggestions.flatMap(({ person, hasEmail, holds }) => (hasEmail || holds ? [] : [person])),
    },
    { value: "found" as const, items: found },
  ].filter((group) => group.items.length > 0);

  const { loading, answersPreviousTerm, unreadPage, noMatches } = searchListState(list, {
    query: open ? typed : "",
    debounced: term,
    asked,
    shown: found.length,
  });
  // INVARIANT: every option answers the typed text, so no highlight and no Enter can pick from an older search.
  const offered = answersPreviousTerm ? [] : groups;
  const scroller = useRef<HTMLDivElement>(null);
  const [shownListHeight, setShownListHeight] = useState<number>();
  const waiting = answersPreviousTerm || (asked && loading && list.data === undefined);
  const holdsListHeight = waiting && shownListHeight !== undefined;
  const marker = useAutoLoadOnScroll({
    hasNextPage: unreadPage,
    isFetchingNextPage: list.isFetchingNextPage,
    fetchNextPage: () => void list.fetchNextPage(),
    root: scroller,
  });
  const emptyKey = pickerEmptyKey({ stale: answersPreviousTerm, failed: asked && list.isError, noMatches, loading, asked });
  const hint = shown.inline && emptyKey === "identities.picker.hint" ? shown.hint : undefined;
  const empty = hint ?? (emptyKey ? t(emptyKey) : null);

  const search = (
    <ComboboxInput
      showTrigger={false}
      aria-label={t("identities.picker.placeholder")}
      placeholder={t("identities.picker.placeholder")}
      maxLength={MAX_SEARCH_CHARS}
      className="max-md:text-base"
      onKeyDown={(event) => {
        // WORKAROUND: Base UI closes the popup on an Enter with no option, and the closing drops the search.
        if (event.key === "Enter" && offered.length === 0) event.preventBaseUIHandler();
      }}
    />
  );
  const options = (
    <>
      {/* WORKAROUND: the kit pads the empty part even while it hides its text, which leaves a gap above a full list. */}
      {offered.length === 0 && empty ? (
        <ComboboxEmpty style={holdsListHeight ? { minHeight: shownListHeight } : undefined}>{empty}</ComboboxEmpty>
      ) : null}
      {/* WORKAROUND: an IntersectionObserver ignores targets outside its root, so the marker stays inside the list. */}
      <ComboboxList ref={scroller} hidden={holdsListHeight}>
        {offered.map((group, index) => {
          const label = GROUP_LABEL[group.value];
          return (
            <ComboboxGroup key={group.value} items={group.items}>
              {index > 0 ? <ComboboxSeparator /> : null}
              {label ? <ComboboxLabel>{t(label, { count: accounts })}</ComboboxLabel> : null}
              {group.items.map((person) => (
                // WORKAROUND: the kit recolours a highlighted option but not its muted detail line, which then fails contrast.
                <ComboboxItem key={person.person_id} value={person} className="[&[data-highlighted]_p]:text-inherit">
                  <PersonFace person={person} />
                </ComboboxItem>
              ))}
            </ComboboxGroup>
          );
        })}
        {unreadPage ? (
          <p ref={marker} aria-live="polite" className="px-3 py-2 text-sm text-muted-foreground">
            {list.isFetchingNextPage ? t("identities.picker.loading_more") : null}
          </p>
        ) : null}
      </ComboboxList>
    </>
  );

  return (
    <Combobox<PersonSummary>
      items={offered}
      value={shown.inline ? null : shown.value}
      filter={null}
      itemToStringLabel={(person) => personName(person) ?? t("identities.person.unnamed")}
      isItemEqualToValue={samePerson}
      autoHighlight={HIGHLIGHT_FIRST}
      onValueChange={(person) => {
        if (person) onPick(person);
      }}
      onInputValueChange={(text) => {
        // INVARIANT: the list is measured before the new text renders, while it still shows the results the admin sees.
        if (!waiting) setShownListHeight(offered.length > 0 ? scroller.current?.offsetHeight : undefined);
        setTyped(text);
      }}
      inline={shown.inline}
      open={open}
      onOpenChange={shown.inline ? undefined : shown.onOpenChange}
    >
      {shown.inline ? (
        <>
          {/* WORKAROUND: the kit widens its search field only inside its popup. */}
          <div className="flex flex-col *:w-auto">{search}</div>
          {options}
        </>
      ) : (
        <>
          <PickerTrigger {...shown} />
          <ComboboxContent className="min-w-80 md:min-w-96">
            {search}
            {options}
          </ComboboxContent>
        </>
      )}
    </Combobox>
  );
}

function PickerTrigger({
  value,
  label,
  placeholder,
  shortPlaceholder,
  offered = false,
  onRevert,
  open,
  triggerProps,
}: PopupProps) {
  const { t } = useTranslation();
  const stagedNote = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const note = onRevert ? t("identities.table.staged") : offered ? t("identities.table.offered") : null;
  const mark = onRevert ? t("identities.table.not_saved") : offered ? t("identities.table.suggested") : null;

  return (
    // INVARIANT: the wrapper stays while a pick comes and goes, so the trigger keeps its focus.
    <div className="relative w-full min-w-0">
      <ComboboxTrigger
        ref={trigger}
        variant="select"
        // WORKAROUND: the undo button takes the corner of the chevron, as the kit's clear button does in a combobox input.
        className={cn("w-full", onRevert && "border-primary [&>svg]:invisible")}
        aria-label={label}
        aria-describedby={note ? stagedNote : undefined}
        onKeyDown={(event) => {
          if (!onRevert || open || event.key !== "Escape") return;
          event.preventDefault();
          event.stopPropagation();
          onRevert();
        }}
        {...triggerProps}
      >
        {value ? (
          <PersonInline person={value} mark={mark ? <Badge variant="outline">{mark}</Badge> : undefined} />
        ) : (
          <Placeholder text={placeholder} short={shortPlaceholder} />
        )}
        {note ? (
          <span id={stagedNote} hidden>
            {note}
          </span>
        ) : null}
      </ComboboxTrigger>
      {onRevert ? (
        <InputGroupButton
          icon={<X />}
          aria-label={t("identities.table.undo_pick")}
          className="absolute end-1 top-1/2 -translate-y-1/2"
          onClick={() => {
            onRevert();
            trigger.current?.focus();
          }}
        />
      ) : null}
    </div>
  );
}
