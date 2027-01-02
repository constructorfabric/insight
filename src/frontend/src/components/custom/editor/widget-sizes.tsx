import { useQuery } from "@tanstack/react-query";

import type { WidgetSize } from "@/api/custom-client";
import { FieldSelect } from "@/components/alerts/field-select";
import { sizedWidgets, WIDGET_SIZES } from "@/lib/custom/widget-size";
import { catalogueQuery } from "@/queries/custom";
import { TEXT_BODY, TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

export function WidgetSizes({
  document,
  onResize,
}: {
  document: Record<string, unknown>;
  onResize: (place: number, size: WidgetSize) => void;
}) {
  const catalogue = useQuery(catalogueQuery("widgets"));
  const names = new Map(catalogue.data?.map((one) => [one.id, one.name]));
  const sized = sizedWidgets(document);
  if (sized.length === 0) return null;

  return (
    <fieldset className="flex flex-col gap-2">
      <legend className={cn(TEXT_LABEL, "mb-1 font-medium")}>
        Widget sizes
      </legend>
      {sized.map(({ place, widget, size }) => {
        const name = names.get(widget) ?? widget;
        return (
          <div key={place} className="flex items-center gap-3">
            <span className={cn(TEXT_BODY, "min-w-0 flex-1 truncate")}>
              {name}
            </span>
            <FieldSelect
              id={`widget-size-${place}`}
              label={`Size of ${name}`}
              value={size}
              options={WIDGET_SIZES}
              className="w-40"
              onChange={(next) => {
                const picked = WIDGET_SIZES.find(
                  (option) => option.value === next
                );
                if (picked) onResize(place, picked.value);
              }}
            />
          </div>
        );
      })}
    </fieldset>
  );
}
