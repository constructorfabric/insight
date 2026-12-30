import { render, screen, within } from "@testing-library/react";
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

  it("drafts a date as it is typed, and as it is picked from the calendar", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ title: "Start", format: "date" })}
        initial={{ kind: "date", value: "" }}
        seen={seen}
      />
    );
    const start = screen.getByRole("textbox", { name: "Start" });

    await user.type(start, "2026-01-0");
    expect(last(seen)).toEqual({ kind: "date", value: "2026-01-0" });
    await user.type(start, "1");
    expect(start).toHaveValue("2026-01-01");

    await user.click(
      screen.getByRole("button", { name: "Choose Start on a calendar" })
    );
    await user.click(
      await screen.findByRole("button", { name: /January 15th, 2026/ })
    );
    expect(last(seen)).toEqual({ kind: "date", value: "2026-01-15" });
    expect(start).toHaveValue("2026-01-15");

    start.focus();
    await user.keyboard("{ArrowDown}");
    await user.click(
      await screen.findByRole("button", { name: /January 15th, 2026/ })
    );
    expect(start).toHaveValue("2026-01-15");
  });

  it("shows six weeks for a month that needs fewer", async () => {
    const user = userEvent.setup();
    render(
      <Harness
        of={field({ title: "Start", format: "date" })}
        initial={{ kind: "date", value: "2026-02-01" }}
        seen={[]}
      />
    );

    await user.click(
      screen.getByRole("button", { name: "Choose Start on a calendar" })
    );

    const month = await screen.findByRole("grid", { name: "February 2026" });
    expect(within(month).getAllByRole("row")).toHaveLength(6);
  });

  it.each([
    ["textbox", { format: "date" }, { kind: "date", value: "" }],
    ["combobox", { type: "array" }, { kind: "list", value: [], typed: "" }],
  ] satisfies [string, Partial<CatalogField>, FieldDraft][])(
    "marks the %s of a refused field invalid and describes the problem",
    (role, of, initial) => {
      render(
        <Harness
          of={field(of)}
          initial={initial}
          problem="Enter a value."
          seen={[]}
        />
      );

      const box = screen.getByRole(role);
      expect(box).toBeInvalid();
      expect(box).toHaveAccessibleDescription(
        expect.stringContaining("Enter a value.")
      );
    }
  );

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
    [undefined, ["a{1", "3}"]],
    ["regex", ["a{1,3}"]],
  ])(
    "takes a typed comma in a list of format %s as %j",
    async (format, value) => {
      const user = userEvent.setup();
      const seen: FieldDraft[] = [];
      render(
        <Harness
          of={field({ type: "array", items: "string", format })}
          initial={{ kind: "list", value: [], typed: "" }}
          seen={seen}
        />
      );

      await user.type(screen.getByRole("combobox"), "a{{1,3}{Enter}");

      expect(last(seen)).toEqual({ kind: "list", value, typed: "" });
    }
  );

  it.each([
    ["text", { type: "string" }, ""],
    ["lines", { type: "array" }, "Enter one value per line."],
  ] as const)(
    "takes line breaks in a multiline field of kind %s",
    async (kind, of, hint) => {
      const user = userEvent.setup();
      const seen: FieldDraft[] = [];
      render(
        <Harness
          of={field({ ...of, multiline: true })}
          initial={{ kind, value: "" }}
          problem="Item 2: Enter a value."
          seen={seen}
        />
      );

      const box = screen.getByRole("textbox", { name: "Example" });
      await user.type(box, "a,b{Enter}c");

      expect(last(seen)).toEqual({ kind, value: "a,b\nc" });
      expect(box).toBeInvalid();
      expect(box).toHaveAccessibleDescription(
        `${hint} Item 2: Enter a value.`.trim()
      );
    }
  );

  it("masks a secret even when its field is multiline", () => {
    render(
      <Harness
        of={field({ secret: true, multiline: true })}
        initial={{
          kind: "secret",
          set: false,
          action: { kind: "replace", value: "" },
        }}
        seen={[]}
      />
    );

    expect(screen.getByLabelText("Example")).toHaveAttribute(
      "type",
      "password"
    );
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  });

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

  it("shows a saved secret as dots in the ordinary input, with no value in the page", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    const { container } = render(
      <Harness
        of={field({ secret: true, required: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        seen={seen}
      />
    );

    const input = screen.getByLabelText(/Token/);
    expect(container.querySelector("label")).toHaveTextContent("Token*");
    expect(input).toHaveAttribute("type", "password");
    expect(input).toHaveAttribute("placeholder", expect.stringMatching(/^•+$/));
    expect(input).toHaveValue("");
    expect(input).toHaveAccessibleDescription("Saved");
    expect(screen.queryByRole("button")).toBeNull();

    await user.type(input, "x");
    expect(last(seen)).toEqual({
      kind: "secret",
      set: true,
      action: { kind: "replace", value: "x" },
    });
    await user.clear(input);
    expect(last(seen)).toEqual({
      kind: "secret",
      set: true,
      action: { kind: "keep" },
    });
  });

  it("empties the input of a saved secret that the service refuses to keep", () => {
    render(
      <Harness
        of={field({ secret: true, required: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        problem="Enter this value again."
        seen={[]}
      />
    );

    const input = screen.getByLabelText(/Token/);
    expect(input).not.toHaveAttribute("placeholder");
    expect(input).toBeRequired();
    expect(input).toHaveAccessibleDescription("Enter this value again.");
  });

  it("clears an optional saved secret and leaves its input empty and focused", async () => {
    const user = userEvent.setup();
    const seen: FieldDraft[] = [];
    render(
      <Harness
        of={field({ secret: true, title: "Token" })}
        initial={{ kind: "secret", set: true, action: { kind: "keep" } }}
        seen={seen}
      />
    );

    await user.click(screen.getByRole("button", { name: "Clear" }));

    expect(last(seen)).toEqual({
      kind: "secret",
      set: true,
      action: { kind: "clear" },
    });
    const input = screen.getByLabelText("Token");
    expect(input).not.toHaveAttribute("placeholder");
    expect(input).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
  });
});
