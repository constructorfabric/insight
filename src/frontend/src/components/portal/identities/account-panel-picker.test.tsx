// @vitest-environment jsdom
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { AccountMatch, PersonSummary } from "@/api/identity-client";

const BOB: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000b0", display_name: "Bob Park" };
const CAROL: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000c0", display_name: "Carol Chen" };
const DAN: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000d0", display_name: "Dan Ito" };

vi.mock("@/hooks/use-debounced-value", () => ({
  useDebouncedValue: <T,>(value: T) => value,
}));
vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  usePersonAccounts: () => ({ data: undefined }),
  useAccountBinding: () => ({ data: undefined, isLoading: true, isError: false, refetch: vi.fn() }),
  usePersonList: (q: string) => ({
    data: q ? { pages: [{ items: [BOB, CAROL, DAN] }] } : undefined,
    isFetching: false,
    isFetchingNextPage: false,
    isPlaceholderData: false,
    isError: false,
    hasNextPage: false,
    fetchNextPage: vi.fn(),
  }),
}));

import { AccountPanel } from "./account-panel";

const ACCOUNT: AccountMatch = {
  source: "github",
  source_id: "s1",
  account_id: "dev-1",
  email: "ann@example.com",
  person: BOB,
  address_holder: CAROL,
  excluded: false,
  bound_by_operator: false,
};

describe("the account drawer's person search", () => {
  it("says what to type before the admin types", async () => {
    render(<AccountPanel account={{ ...ACCOUNT, address_holder: null }} running={false} onDecide={vi.fn()} />);

    await userEvent.click(screen.getByRole("combobox", { name: "Someone else" }));

    expect(await screen.findByText("Type a name or email")).toBeInTheDocument();
  });

  it.each([
    ["Someone else", ACCOUNT],
    ["Assign to", { ...ACCOUNT, person: null }],
  ])("names the picker %s, as its heading says", (label, subject) => {
    render(<AccountPanel account={subject} running={false} onDecide={vi.fn()} />);

    expect(screen.getByRole("combobox", { name: label })).toBeInTheDocument();
  });

  it("hides the holder and the suggested people, and keeps a pick in the picker until Escape undoes it", async () => {
    const onDecide = vi.fn();
    render(<AccountPanel account={ACCOUNT} running={false} onDecide={onDecide} />);
    const picker = screen.getByRole("combobox", { name: "Someone else" });

    await userEvent.click(picker);
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "a");

    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["DIDan Ito"]);

    await userEvent.click(options[0]!);

    expect(picker).toHaveTextContent("Dan Ito");
    expect(picker).toHaveAccessibleDescription("Not saved. Press Escape to undo the change.");
    expect(within(screen.getByRole("list", { name: "Suggested people" })).queryByText("Dan Ito")).not.toBeInTheDocument();
    picker.focus();
    await userEvent.keyboard("{Escape}");

    expect(picker).toHaveTextContent("Choose a person");
    expect(onDecide).not.toHaveBeenCalled();
  });
});
