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
  Sparkles,
  TestTube,
  Users,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Badge,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemMedia,
  ItemTitle,
} from "@gears-frontx/ui-kit";
import type { CatalogEntry } from "@/api/connector-instances-client";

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

function byArea(catalog: readonly CatalogEntry[]): [string, CatalogEntry[]][] {
  const areas = new Map<string, CatalogEntry[]>();
  for (const entry of catalog.toSorted((a, b) =>
    a.title.localeCompare(b.title)
  ))
    areas.set(entry.area, [...(areas.get(entry.area) ?? []), entry]);
  return [...areas].sort(([a], [b]) => a.localeCompare(b));
}

export function ConnectorPicker({
  catalog,
  onPick,
}: {
  catalog: readonly CatalogEntry[];
  onPick: (entry: CatalogEntry) => void;
}) {
  const { t } = useTranslation();

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("connectors.manage.pick_title")}</DialogTitle>
        <DialogDescription>
          {t("connectors.manage.pick_description")}
        </DialogDescription>
      </DialogHeader>
      <div className="flex max-h-[60vh] flex-col gap-3 overflow-y-auto">
        {byArea(catalog).map(([area, entries]) => {
          const Icon = AREA_ICON[area] ?? Plug;
          const heading = `connector-area-${area}`;
          return (
            <section key={area} className="flex flex-col gap-2">
              <p id={heading} className="px-1 text-xs text-muted-foreground">
                {t(`connectors.manage.areas.${area}`, { defaultValue: area })}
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
                        disabled={!entry.ui_supported}
                        onClick={() => onPick(entry)}
                      />
                    }
                    className="text-left enabled:cursor-pointer disabled:opacity-70"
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
                    {!entry.ui_supported && (
                      <ItemActions>
                        <Badge variant="secondary">
                          {t("connectors.manage.operator_only")}
                        </Badge>
                      </ItemActions>
                    )}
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
