import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useRef, useState } from "react";

import type { DefinitionKind } from "@/api/custom-client";
import {
  Combobox,
  ComboboxContent,
  ComboboxEmpty,
  ComboboxInput,
  ComboboxItem,
  ComboboxList,
} from "@gears-frontx/ui-kit";
import { refusal } from "@/components/custom/refusal";
import { useAutoLoadOnScroll } from "@/hooks/use-auto-load-on-scroll";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import type { Describing } from "@/lib/custom/editor/aria";
import { withoutPagingRepeats } from "@/lib/paging";
import { TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";
import {
  dashboardReadQuery,
  definitionPagesQuery,
  metricQuery,
  widgetQuery,
} from "@/queries/custom";

const SEARCH_DEBOUNCE_MS = 300;

const NOUN: Record<DefinitionKind, { one: string; many: string }> = {
  metrics: { one: "metric", many: "metrics" },
  widgets: { one: "widget", many: "widgets" },
  dashboards: { one: "dashboard", many: "dashboards" },
};

export function DefinitionPicker({
  kind,
  id,
  value,
  describe,
  onChange,
}: {
  kind: DefinitionKind;
  id: string;
  value: string;
  describe?: Describing;
  onChange: (id: string) => void;
}) {
  const noun = NOUN[kind];
  const [typed, setTyped] = useState("");
  const searching = useDebouncedValue(typed, SEARCH_DEBOUNCE_MS).trim();
  const found = useInfiniteQuery(definitionPagesQuery(kind, searching));
  const chosenName = useStoredName(kind, value);
  const items = withoutPagingRepeats(
    found.data?.pages.flatMap((page) => page.items) ?? []
  );
  const labels = new Map(items.map((item) => [item.id, item.name] as const));
  const ids = items.map((item) => item.id);
  const labelOf = (option: string) =>
    labels.get(option) ?? (option === value ? chosenName : option);
  const list = useRef<HTMLDivElement>(null);
  const marker = useAutoLoadOnScroll({
    hasNextPage: found.hasNextPage,
    isFetchingNextPage: found.isFetchingNextPage,
    fetchNextPage: () => void found.fetchNextPage(),
    root: list,
  });

  return (
    <Combobox<string>
      items={ids}
      itemToStringLabel={labelOf}
      filter={null}
      value={value === "" ? null : value}
      onValueChange={(next) => onChange(next ?? "")}
      onInputValueChange={setTyped}
    >
      <ComboboxInput
        id={id}
        {...describe}
        placeholder={`Search ${noun.many}`}
        className="w-full"
        onKeyDown={(event) => {
          // WORKAROUND: Base UI removes the chosen value on Escape when the list is closed, so its key handler does not run.
          if (event.key === "Escape") event.preventBaseUIHandler();
        }}
      />
      <ComboboxContent>
        {/* WORKAROUND: the kit pads the empty part even while it hides its
            text, which leaves a gap above a full list. */}
        {ids.length === 0 ? (
          <ComboboxEmpty>
            {found.isError ? (
              <>
                {refusal(found.error, `Couldn't load ${noun.many}.`)}{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={() => void found.refetch()}
                >
                  Retry
                </button>
              </>
            ) : found.isPending ? (
              "Searching…"
            ) : (
              `No ${noun.one} matches.`
            )}
          </ComboboxEmpty>
        ) : null}
        <ComboboxList ref={list}>
          {ids.map((option) => (
            <ComboboxItem key={option} value={option}>
              {labelOf(option)}
            </ComboboxItem>
          ))}
          {found.isFetchNextPageError ? (
            <p
              role="alert"
              className={cn(TEXT_LABEL, "px-3 py-2 text-destructive")}
            >
              {refusal(found.error, `Couldn't load more ${noun.many}.`)}{" "}
              <button
                type="button"
                className="underline"
                onClick={() => void found.fetchNextPage()}
              >
                Retry
              </button>
            </p>
          ) : found.hasNextPage ? (
            <p
              ref={marker}
              role="presentation"
              aria-hidden={!found.isFetchingNextPage}
              className={cn(TEXT_LABEL, "px-3 py-2")}
            >
              {found.isFetchingNextPage ? "Loading more…" : " "}
            </p>
          ) : null}
        </ComboboxList>
      </ComboboxContent>
    </Combobox>
  );
}

function useStoredName(kind: DefinitionKind, id: string): string {
  const asked = id !== "";
  const metric = useQuery({
    ...metricQuery(id),
    enabled: asked && kind === "metrics",
  });
  const widget = useQuery({
    ...widgetQuery(id),
    enabled: asked && kind === "widgets",
  });
  const dashboard = useQuery({
    ...dashboardReadQuery(id),
    enabled: asked && kind === "dashboards",
  });

  switch (kind) {
    case "metrics":
      return shownName(metric, id);
    case "widgets":
      return shownName(widget, id);
    case "dashboards":
      return shownName(dashboard, id);
  }
}

function shownName(
  read: { data?: { name: string }; isError: boolean },
  id: string
): string {
  if (read.data) return read.data.name;
  return read.isError ? id : "";
}
