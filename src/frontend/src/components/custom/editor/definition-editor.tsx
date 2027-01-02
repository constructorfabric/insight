import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState, type KeyboardEvent } from "react";

import {
  DEFINITION_NAME_MAX,
  WIDGET_DESCRIPTION_MAX,
  type EditableKind,
} from "@/api/custom-client";
import { Row } from "@/components/custom/editor/controls";
import { TextView } from "@/components/custom/editor/text-view";
import { WidgetSizes } from "@/components/custom/editor/widget-sizes";
import { Button, Input } from "@gears-frontx/ui-kit";
import { describing } from "@/lib/custom/editor/aria";
import {
  change,
  hold,
  read,
  retype,
  sendable,
  type Held,
} from "@/lib/custom/editor/document";
import { NOUNS } from "@/lib/custom/editor/kinds";
import { resized } from "@/lib/custom/widget-size";
import { refusals } from "@/lib/custom/editor/violations";
import { catalogueQuery, useStoreDefinition } from "@/queries/custom";
import { TEXT_BODY, TEXT_LABEL } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const DESCRIPTION_HINT = "Shown with the widget on a board.";

function keepEnterFromSubmitting(event: KeyboardEvent<HTMLFormElement>) {
  if (event.key === "Enter" && event.target instanceof HTMLInputElement) {
    event.preventDefault();
  }
}

export function DefinitionEditor({
  kind,
  id,
  name,
  document,
  onStored,
}: {
  kind: EditableKind;
  id?: string;
  name?: string;
  document?: Record<string, unknown>;
  onStored: (id: string) => void;
}) {
  const noun = NOUNS[kind];
  const [called, setCalled] = useState(name ?? "");
  const [held, setHeld] = useState<Held>(() => hold(document));
  const store = useStoreDefinition();

  const datasetCatalogue = useQuery(catalogueQuery("datasets"));
  const datasets = () => datasetCatalogue.data?.map((item) => item.id) ?? [];

  const refused = refusals(store.error, "Couldn't store it.");
  const given = called.trim();
  const isDataset = kind === "datasets";
  const creating = id === undefined;
  const wouldReplaceDataset =
    isDataset && creating && datasets().includes(given);
  const described = read(held.document, ["description"]);

  const submit = () => {
    if (given === "" || wouldReplaceDataset || !sendable(held)) return;
    store.mutate(
      { kind, id, name: given, body: held.document },
      { onSuccess: (storedId) => onStored(storedId) }
    );
  };

  return (
    <form
      className="flex flex-col gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
      onKeyDown={keepEnterFromSubmitting}
    >
      {isDataset && !creating ? (
        <div className="flex flex-col gap-1">
          <span className={cn(TEXT_LABEL, "font-medium")}>Name</span>
          <span className={cn(TEXT_BODY, "font-mono")}>{name}</span>
          <p className={cn(TEXT_LABEL, "text-muted-foreground")}>
            A dataset keeps its name: records are sent to it by this name.
          </p>
        </div>
      ) : (
        <div className="flex flex-col gap-1">
          <label
            htmlFor="definition-name"
            className={cn(TEXT_LABEL, "font-medium")}
          >
            Name
          </label>
          <Input
            id="definition-name"
            value={called}
            maxLength={isDataset ? undefined : DEFINITION_NAME_MAX}
            aria-invalid={wouldReplaceDataset || undefined}
            aria-describedby={isDataset ? "definition-name-hint" : undefined}
            className={cn("w-full max-w-72", isDataset && "font-mono")}
            onChange={(event) => setCalled(event.target.value)}
          />
          {isDataset ? (
            <p
              id="definition-name-hint"
              className={cn(TEXT_LABEL, "text-muted-foreground")}
            >
              The identifier: what the API path, metrics and anything sending
              records call this dataset. Letters, digits, <code>_</code> and{" "}
              <code>-</code>.
            </p>
          ) : null}
          {wouldReplaceDataset ? (
            <p role="alert" className={cn(TEXT_LABEL, "text-destructive")}>
              A {noun} called <code>{given}</code> already exists.{" "}
              <Link
                to="/dashboards/edit/$kind/$name"
                params={{ kind, name: given }}
                search
                className="underline decoration-dotted underline-offset-4"
              >
                Open it
              </Link>{" "}
              instead of writing over it.
            </p>
          ) : null}
        </div>
      )}

      {kind === "widgets" ? (
        <Row
          id="definition-description"
          label="Description"
          hint={DESCRIPTION_HINT}
        >
          <Input
            id="definition-description"
            {...describing("definition-description", {
              hint: DESCRIPTION_HINT,
            })}
            value={typeof described === "string" ? described : ""}
            maxLength={WIDGET_DESCRIPTION_MAX}
            disabled={!sendable(held)}
            className="w-full"
            onChange={(event) => {
              const text = event.target.value;
              setHeld((was) =>
                change(was, ["description"], text === "" ? undefined : text)
              );
            }}
          />
        </Row>
      ) : null}

      <div className="flex flex-col gap-1">
        <TextView
          id="definition-text"
          label={`${noun} as text`}
          text={held.text}
          unparsed={held.unparsed}
          onChange={(text) => setHeld((was) => retype(was, text))}
        />
        {refused.length === 0 ? null : (
          <ul
            className={cn(TEXT_LABEL, "flex flex-col gap-0.5 text-destructive")}
          >
            {refused.map((said, index) => (
              <li key={`${index}:${said}`} role="alert">
                {said}
              </li>
            ))}
          </ul>
        )}
      </div>

      {kind === "dashboards" && !held.unparsed ? (
        <WidgetSizes
          document={held.document}
          onResize={(place, size) =>
            setHeld((was) => hold(resized(was.document, place, size)))
          }
        />
      ) : null}

      <div className="flex items-center gap-2">
        <Button
          type="submit"
          disabled={given === "" || wouldReplaceDataset || !sendable(held)}
          loading={store.isPending}
        >
          Save
        </Button>
        {held.unparsed ? (
          <span className={cn(TEXT_LABEL, "text-muted-foreground")}>
            The text has to parse before this can be sent.
          </span>
        ) : null}
      </div>
    </form>
  );
}
