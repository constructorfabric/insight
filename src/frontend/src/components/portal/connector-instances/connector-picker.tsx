import {
  BookOpen,
  Compass,
  FlaskConical,
  GitBranch,
  Handshake,
  LifeBuoy,
  ListChecks,
  MessagesSquare,
  Plug,
  Search,
  Sparkles,
  TestTube,
  Users,
  type LucideIcon,
} from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import {
  DialogHeader,
  DialogTitle,
  Input,
  Item,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemMedia,
  ItemTitle,
} from "@gears-frontx/ui-kit";
import type { CatalogEntry } from "@/api/connector-instances-client";
import { useConnectorCatalog } from "@/queries/connector-instances";

import { DialogRead } from "./dialog-read";

const AREA_ICON: Record<string, LucideIcon> = {
  ai: Sparkles,
  collaboration: MessagesSquare,
  crm: Handshake,
  "dev-portal": Compass,
  git: GitBranch,
  "hr-directory": Users,
  quality: FlaskConical,
  support: LifeBuoy,
  "task-tracking": ListChecks,
  testing: TestTube,
  wiki: BookOpen,
};

function matchesByArea(
  catalog: readonly CatalogEntry[],
  query: string,
  areaName: (area: string) => string
): [string, CatalogEntry[]][] {
  const wanted = query.trim().toLowerCase();
  const matches = catalog.filter((entry) =>
    [entry.title, areaName(entry.area)].some((text) =>
      text.toLowerCase().includes(wanted)
    )
  );

  const areas = new Map<string, CatalogEntry[]>();
  for (const entry of matches.toSorted(
    (a, b) =>
      Number(b.ui_supported) - Number(a.ui_supported) ||
      a.title.localeCompare(b.title)
  ))
    areas.set(entry.area, [...(areas.get(entry.area) ?? []), entry]);
  return [...areas].sort(([a], [b]) => a.localeCompare(b));
}

export function ConnectorPicker({
  onPick,
}: {
  onPick: (entry: CatalogEntry) => void;
}) {
  const { t } = useTranslation();
  const { data, isError, refetch } = useConnectorCatalog();
  if (!data)
    return (
      <DialogRead
        title={t("connectors.manage.pick_title")}
        failed={isError}
        onRetry={() => refetch()}
      />
    );

  const bundled = new Set(
    data.flatMap((entry) => entry.bundled_connectors.map(({ name }) => name))
  );
  return (
    <CatalogPicker
      catalog={data.filter((entry) => !bundled.has(entry.name))}
      onPick={onPick}
    />
  );
}

function CatalogPicker({
  catalog,
  onPick,
}: {
  catalog: readonly CatalogEntry[];
  onPick: (entry: CatalogEntry) => void;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const areaName = (area: string) =>
    t(`connectors.manage.areas.${area}`, { defaultValue: area });
  const groups = matchesByArea(catalog, query, areaName);

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("connectors.manage.pick_title")}</DialogTitle>
      </DialogHeader>
      <div>
        <Input
          type="search"
          autoFocus
          icon={<Search />}
          placeholder={t("connectors.manage.search")}
          aria-label={t("connectors.manage.search")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </div>
      <div className="flex h-[60vh] flex-col gap-3 overflow-y-auto">
        {groups.length === 0 && (
          <p role="status" className="px-1 text-sm text-muted-foreground">
            {t("connectors.manage.no_matches")}
          </p>
        )}
        {groups.map(([area, entries]) => {
          const Icon = AREA_ICON[area] ?? Plug;
          const heading = `connector-area-${area}`;
          return (
            <section key={area} className="flex flex-col gap-2">
              <p id={heading} className="px-1 text-xs text-muted-foreground">
                {areaName(area)}
              </p>
              <ItemGroup aria-labelledby={heading} className="gap-2">
                {entries.map((entry) => (
                  <Item
                    key={entry.name}
                    variant={entry.ui_supported ? "outline" : "muted"}
                    size="sm"
                    render={
                      <button
                        type="button"
                        aria-disabled={!entry.ui_supported || undefined}
                        onClick={
                          entry.ui_supported ? () => onPick(entry) : undefined
                        }
                      />
                    }
                    className="cursor-pointer text-left aria-disabled:cursor-default"
                  >
                    <ItemMedia variant="icon">
                      <Icon />
                    </ItemMedia>
                    <ItemContent>
                      <ItemTitle>{entry.title}</ItemTitle>
                      {!entry.ui_supported && (
                        <ItemDescription>
                          {t("connectors.manage.ask_operator")}
                        </ItemDescription>
                      )}
                    </ItemContent>
                  </Item>
                ))}
              </ItemGroup>
            </section>
          );
        })}
      </div>
    </>
  );
}
