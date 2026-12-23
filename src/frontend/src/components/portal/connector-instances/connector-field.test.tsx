import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it } from "vitest";

import type { CatalogField } from "@/api/connector-instances-client";
import type { FieldDraft } from "@/lib/portal/connector-form";

import { ConnectorField } from "./connector-field";

const field = (rest: Partial<CatalogField>): CatalogField => ({
  key: "example",
  title: "Example",
  type: "string",
  required: false,
  secret: false,
  credential_route: false,
  ...rest,
});

function Harness({
  of,
  initial,
  problem,
  required,
  note,
  seen,
}: {
  of: CatalogField;
  initial: FieldDraft;
  problem?: string;
  required?: boolean;
  note?: string;
  seen: FieldDraft[];
}) {
  const [draft, setDraft] = useState(initial);
  return (
    <ConnectorField
      field={of}
      draft={draft}
      problem={problem}
      required={required}
      note={note}
      onChange={(next) => {
        seen.push(next);
        setDraft(next);
      }}
    />
  );
}

const last = (seen: FieldDraft[]) => seen.at(-1);

describe("ConnectorField", () => {
  it("shows the title, the help text and a required mark", () => {
    render(
      <Harness
        of={field({ required: true, description: "Read from this date." })}
        initial={{ kind: "text", value: "" }}
        seen={[]}
      />
    );

    const input = screen.getByRole("textbox", { name: /Example/ });
    expect(input).toBeRequired();
    expect(input).toHaveAccessibleDescription("Read from this date.");
  });

  it("marks an optional secret required when it must be entered again, and says why", () => {
    render(
      <Harness
        of={field({ secret: true, description: "The API token." })}
        initial={{
          kind: "secret",
          set: false,
          action: { kind: "replace", value: "" },
        }}
        required
        note="Enter it again. The address or account changed."
        seen={[]}
      />
    );

    const input = screen.getByLabelText(/Example/);
    expect(input).toBeRequired();
    expect(input).toHaveAccessibleDescription(
      "Enter it again. The address or account changed. The API token."
    );
  });

  it.each([
    {
      of: field({ pattern: "[a-z]+" }),
      initial: { kind: "text", value: "" },
      role: "textbox",
      limits: { pattern: "[a-z]+" },
    },
    {
      of: field({ type: "integer", minimum: 1, maximum: 300 }),
      initial: { kind: "number", value: "" },
      role: "spinbutton",
      limits: { min: "1", max: "300" },
    },
  ] satisfies {
    of: CatalogField;
    initial: FieldDraft;
    role: string;
    limits: Record<string, string>;
  }[])(
    "gives the $role input the native limits of the field",
    ({ of, initial, role, limits }) => {
      render(<Harness of={of} initial={initial} seen={[]} />);

      const input = screen.getByRole(role, { name: "Example" });
      for (const [name, value] of Object.entries(limits))
        expect(input).toHaveAttribute(name, value);
    }
  );

  it("shows the problem the service named for the field", () => {
    render(
      <Harness
        of={field({})}
        initial={{ kind: "text", value: "" }}
        problem="Enter a value."
        seen={[]}
      />
    );

    expect(screen.getByRole("textbox", { name: "Example" })).toHaveAttribute(
      "aria-invalid",
      "true"
    );
    expect(screen.getByText("Enter a value.")).toBeInTheDocument();
  });

  it("drafts the digits typed into an integer field as text", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ title: "Size", type: "integer" })}
        initial={{ kind: "number", value: "" }}
        seen={seen}
      />
    );

    await user.type(screen.getByRole("spinbutton", { name: "Size" }), "50");
    expect(last(seen)).toEqual({ kind: "number", value: "50" });
  });

  it("keeps a partly typed date and writes it once the date is whole", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <>
        <Harness
          of={field({ key: "a", title: "Start", format: "date" })}
          initial={{ kind: "date", value: "" }}
          seen={seen}
        />
        <Harness
          of={field({ key: "b", title: "Saved", format: "date" })}
          initial={{ kind: "date", value: "2026-03-09" }}
          seen={[]}
        />
      </>
    );
    const start = screen.getByRole("textbox", { name: "Start" });

    await user.type(start, "January 0");
    expect(start).toHaveValue("January 0");
    expect(seen).toEqual([]);
    await user.type(start, "1, 2026");
    expect(last(seen)).toEqual({ kind: "date", value: "2026-01-01" });
    expect(screen.getByRole("textbox", { name: "Saved" })).toHaveValue(
      "March 09, 2026"
    );
  });

  it("toggles a checkbox", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ type: "boolean", title: "Use SSL" })}
        initial={{ kind: "checkbox", value: false }}
        seen={seen}
      />
    );

    await user.click(screen.getByRole("checkbox", { name: "Use SSL" }));
    expect(last(seen)).toEqual({ kind: "checkbox", value: true });
  });

  it("adds list items on Enter and removes them", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ type: "array", items: "string", title: "Organizations" })}
        initial={{ kind: "list", value: ["example-org"], typed: "" }}
        seen={seen}
      />
    );

    await user.type(
      screen.getByRole("combobox", { name: "Organizations" }),
      "example-lab{Enter}"
    );
    expect(last(seen)).toEqual({
      kind: "list",
      value: ["example-org", "example-lab"],
      typed: "",
    });

    await user.click(
      screen.getByRole("button", { name: "Remove example-org" })
    );
    expect(last(seen)).toEqual({
      kind: "list",
      value: ["example-lab"],
      typed: "",
    });
  });

  it("takes only whole numbers into a list of integers", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ type: "array", items: "integer", title: "Projects" })}
        initial={{ kind: "list", value: [], typed: "" }}
        seen={seen}
      />
    );

    const input = screen.getByRole("combobox", { name: "Projects" });
    await user.type(input, "abc{Enter}");
    expect(last(seen)).toEqual({ kind: "list", value: [], typed: "abc" });
    expect(input).toHaveValue("abc");

    await user.clear(input);
    await user.type(input, "12{Enter}");
    expect(last(seen)).toEqual({ kind: "list", value: ["12"], typed: "" });
  });

  it.each([
    ["one value", "string", "example-lab", ["example-org", "example-lab"], ""],
    ["a value it already has", "string", "example-org", ["example-org"], ""],
    ["spaces", "string", "  ", ["example-org"], ""],
    ["a word in a list of numbers", "integer", "abc", ["example-org"], "abc"],
  ] as const)(
    "takes %s left in the list box when focus leaves it",
    async (_case, items, typed, value, left) => {
      const user = userEvent.setup();
      const seen: FieldDraft[] = [];
      render(
        <Harness
          of={field({ type: "array", items, title: "Organizations" })}
          initial={{ kind: "list", value: ["example-org"], typed: "" }}
          seen={seen}
        />
      );
      const input = screen.getByRole("combobox", { name: "Organizations" });

      await user.type(input, typed);
      await user.tab();

      expect(last(seen)).toEqual({ kind: "list", value, typed: left });
      expect(input).toHaveValue(left);
    }
  );

  it.each([
    ["commas", "one, two,one"],
    ["line breaks", "one\r\ntwo\n\none\n"],
  ])("splits a pasted list at its %s", async (_separator, pasted) => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ type: "array", items: "string", title: "Organizations" })}
        initial={{ kind: "list", value: [], typed: "" }}
        seen={seen}
      />
    );

    await user.click(screen.getByRole("combobox", { name: "Organizations" }));
    await user.paste(pasted);

    expect(last(seen)).toEqual({
      kind: "list",
      value: ["one", "two"],
      typed: "",
    });
  });

  it.each([
    [
      "a text field",
      field({ placeholder: "acme" }),
      { kind: "text", value: "" },
      true,
    ],
    [
      "a secret field",
      field({ placeholder: "acme", secret: true }),
      {
        kind: "secret",
        set: false,
        action: { kind: "replace", value: "" },
      },
      true,
    ],
    [
      "an empty list",
      field({ placeholder: "acme", type: "array", items: "string" }),
      { kind: "list", value: [], typed: "" },
      true,
    ],
    [
      "a list with an item",
      field({ placeholder: "acme", type: "array", items: "string" }),
      { kind: "list", value: ["example"], typed: "" },
      false,
    ],
  ] satisfies [string, CatalogField, FieldDraft, boolean][])(
    "shows the example as a placeholder while the field is empty: %s",
    (_name, of, initial, shown) => {
      render(<Harness of={of} initial={initial} seen={[]} />);

      const example = screen.queryByPlaceholderText("acme");
      expect(example !== null).toBe(shown);
      if (example) expect(example).toHaveValue("");
    }
  );

  it("tells how to add more than one value on a list field only", () => {
    render(
      <>
        <Harness
          of={field({ type: "array", items: "string", title: "Organizations" })}
          initial={{ kind: "list", value: [], typed: "" }}
          seen={[]}
        />
        <Harness
          of={field({ key: "b", title: "Address", description: "Its URL." })}
          initial={{ kind: "text", value: "" }}
          seen={[]}
        />
      </>
    );

    expect(
      screen.getByRole("combobox", { name: "Organizations" })
    ).toHaveAccessibleDescription("Press Enter to add another.");
    expect(
      screen.getByRole("textbox", { name: "Address" })
    ).toHaveAccessibleDescription("Its URL.");
  });

  it("asks for a new secret in a password input", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ secret: true, required: true, title: "Token" })}
        initial={{
          kind: "secret",
          set: false,
          action: { kind: "replace", value: "" },
        }}
        seen={seen}
      />
    );

    const input = screen.getByLabelText(/Token/);
    expect(input).toHaveAttribute("type", "password");
    await user.type(input, "x");
    expect(last(seen)).toEqual({
      kind: "secret",
      set: false,
      action: { kind: "replace", value: "x" },
    });
  });

  it("shows a set secret as Set, with Replace and Clear", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ secret: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        seen={seen}
      />
    );

    expect(screen.getByText("Set")).toBeInTheDocument();
    expect(screen.queryByLabelText("Token")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Replace" }));
    expect(screen.getByLabelText("Token")).toHaveAttribute("type", "password");
    await user.click(screen.getByRole("button", { name: "Keep" }));

    await user.click(screen.getByRole("button", { name: "Clear" }));
    expect(last(seen)).toEqual({
      kind: "secret",
      set: true,
      action: { kind: "clear" },
    });
    expect(screen.getByText("Cleared when you save")).toBeInTheDocument();
  });

  it("moves focus to the control each secret choice brings up", async () => {
    const user = userEvent.setup();
    render(
      <Harness
        of={field({ secret: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        seen={[]}
      />
    );
    expect(document.body).toHaveFocus();

    await user.click(screen.getByRole("button", { name: "Replace" }));
    expect(screen.getByLabelText("Token")).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Keep" }));
    expect(screen.getByRole("button", { name: "Replace" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Clear" }));
    expect(screen.getByRole("button", { name: "Keep" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Keep" }));
    expect(screen.getByRole("button", { name: "Replace" })).toHaveFocus();
  });

  it("offers no Clear for a required secret", () => {
    render(
      <Harness
        of={field({ secret: true, required: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        seen={[]}
      />
    );

    expect(screen.getByRole("button", { name: "Replace" })).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Clear" })
    ).not.toBeInTheDocument();
  });
});
