// @vitest-environment jsdom
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState, useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { PersonSummary } from "@/api/identity-client";
import { SEARCH_DEBOUNCE_MS } from "@/queries/identity-resolution";
import { restoreRealTimers } from "@/test/real-timers";

const person = (id: string, display_name: string): PersonSummary => ({
  person_id: `01900000-0000-7000-8000-0000000000${id}`,
  display_name,
});
const CAROL = person("c0", "Carol Chen");
const CAROLINE = person("c1", "Caroline Fox");
const DAN = person("d0", "Dan Ito");
const EVE = person("e0", "Eve Park");
const PEOPLE = [CAROL, CAROLINE, DAN, EVE];

const search = {
  answers: new Map<string, readonly PersonSummary[] | "failed">(),
  previous: undefined as readonly PersonSummary[] | undefined,
  readers: new Set<() => void>(),
  version: 0,
  refetching: new Set<string>(),
};

const matching = (term: string) => PEOPLE.filter((each) => each.display_name?.toLowerCase().includes(term));

function answer(term: string, rows: readonly PersonSummary[] | "failed" = matching(term)) {
  search.answers.set(term, rows);
  search.version += 1;
  act(() => {
    for (const read of search.readers) read();
  });
}

vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  usePersonList: (q: string) => {
    useSyncExternalStore(
      (read) => {
        search.readers.add(read);
        return () => search.readers.delete(read);
      },
      () => search.version,
    );
    const term = q.trim().toLowerCase();
    const got = term === "" ? undefined : search.answers.get(term);
    const base = {
      isError: false,
      isFetching: false,
      isFetchingNextPage: false,
      isPlaceholderData: false,
      hasNextPage: false,
      fetchNextPage: vi.fn(),
    };
    if (got === "failed") return { ...base, data: undefined, isError: true };
    if (got) {
      search.previous = got;
      return { ...base, data: { pages: [{ items: got }] }, isFetching: search.refetching.has(term) };
    }
    return {
      ...base,
      data: search.previous && { pages: [{ items: search.previous }] },
      isPlaceholderData: search.previous !== undefined,
      isFetching: term !== "",
    };
  },
}));

import { PersonCombobox } from "./person-combobox";

const picked = vi.fn();

function Popup() {
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState<PersonSummary | null>(null);
  return (
    <>
      <PersonCombobox
        suggested={[{ person: DAN, hasEmail: true, holds: false }]}
        value={value}
        label="Person for row"
        placeholder="Choose a person"
        open={open}
        onOpenChange={setOpen}
        onPick={(each) => {
          picked(each);
          setValue(each);
        }}
      />
      <button type="button">Next field</button>
    </>
  );
}

const user = () => userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
const holdTheClock = () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  // WORKAROUND: Testing Library flushes its async wrapper with a zero timeout that it advances only under `jest`.
  vi.stubGlobal("jest", { advanceTimersByTime: vi.advanceTimersByTime });
};
const searchField = () => screen.getByRole("combobox", { name: /Search people/ });
const letTheDebounceEnd = () => act(() => vi.advanceTimersByTime(SEARCH_DEBOUNCE_MS));
const highlighted = () =>
  screen
    .queryAllByRole("option")
    .filter((option) => option.hasAttribute("data-highlighted"))
    .map((option) => option.textContent);

const MODES = {
  popup: {
    async start() {
      render(<Popup />);
      await userEvent.click(screen.getByRole("combobox", { name: "Person for row" }));
      await waitFor(() => expect(searchField()).toHaveFocus());
      holdTheClock();
    },
    stillOpen: () => screen.getByRole("combobox", { name: "Person for row" }).getAttribute("aria-expanded") === "true",
  },
  inline: {
    async start() {
      render(<PersonCombobox inline suggested={[{ person: DAN, hasEmail: false, holds: false }]} onPick={picked} />);
      await userEvent.click(searchField());
      holdTheClock();
    },
    stillOpen: () => true,
  },
};

beforeEach(() => {
  search.answers.clear();
  search.previous = undefined;
  search.refetching.clear();
  picked.mockReset();
});

afterEach(() => {
  restoreRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const LIST_HEIGHT_PX = 320;
const giveTheListAHeight = () =>
  vi
    .spyOn(HTMLElement.prototype, "offsetHeight", "get")
    .mockImplementation(function (this: HTMLElement) {
      return this.getAttribute("role") === "listbox" ? LIST_HEIGHT_PX : 0;
    });

const typeAndAnswer = async (keys: string, term: string, rows?: readonly PersonSummary[] | "failed") => {
  await user().keyboard(keys);
  letTheDebounceEnd();
  answer(term, rows);
};

describe.each(Object.entries(MODES))("the %s person picker", (_mode, { start, stillOpen }) => {
  const expectNothingPicked = (text: string) => {
    expect(picked).not.toHaveBeenCalled();
    expect(stillOpen()).toBe(true);
    expect(searchField()).toHaveValue(text);
  };

  it("picks nobody on an Enter typed before the search answers, and keeps the search", async () => {
    await start();

    await user().keyboard("eve{Enter}");
    expectNothingPicked("eve");
    expect(highlighted()).toEqual([]);

    letTheDebounceEnd();
    await user().keyboard("{ArrowDown}{Enter}");
    expectNothingPicked("eve");

    answer("eve");
    await user().keyboard("{Enter}");
    expect(picked.mock.calls).toEqual([[EVE]]);
  });

  it("offers no result of the previous search while a refined search has not answered, and says it is loading", async () => {
    await start();
    await typeAndAnswer("car", "car");

    await user().keyboard("o{ArrowDown}{Enter}");
    expectNothingPicked("caro");
    expect(highlighted()).toEqual([]);
    expect(screen.getByRole("status")).toHaveTextContent("Loading…");

    letTheDebounceEnd();
    await user().keyboard("{ArrowDown}{Enter}");
    expectNothingPicked("caro");
    expect(highlighted()).toEqual([]);
    expect(screen.getByRole("status")).toHaveTextContent("Loading…");
  });

  it("picks the top result on Enter once the search answers", async () => {
    await start();
    await typeAndAnswer("eve", "eve");

    await user().keyboard("{Enter}");

    expect(picked.mock.calls).toEqual([[EVE]]);
  });

  it("picks the top result on Enter after a refined search whose top result stays the same", async () => {
    await start();
    await typeAndAnswer("car", "car");
    await typeAndAnswer("o", "caro");
    expect(highlighted()).toEqual([expect.stringContaining("Carol Chen")]);

    await user().keyboard("{Enter}");

    expect(picked.mock.calls).toEqual([[CAROL]]);
  });

  it("picks the second result on ArrowDown and Enter after a refined search whose top result stays the same", async () => {
    await start();
    await typeAndAnswer("car", "car");
    await typeAndAnswer("o", "caro");

    await user().keyboard("{ArrowDown}{Enter}");

    expect(picked.mock.calls).toEqual([[CAROLINE]]);
  });

  it("picks the top result on Enter after a letter typed and deleted before the search answers", async () => {
    await start();
    await typeAndAnswer("eve", "eve");

    await user().keyboard("x{Backspace}{Enter}");

    expect(picked.mock.calls).toEqual([[EVE]]);
  });

  it("picks the new top result on Enter after a refined search whose top result changes", async () => {
    await start();
    await typeAndAnswer("car", "car");
    await typeAndAnswer("oli", "caroli");
    expect(highlighted()).toEqual([expect.stringContaining("Caroline Fox")]);

    await user().keyboard("{Enter}");

    expect(picked.mock.calls).toEqual([[CAROLINE]]);
  });

  it("keeps the search on Enter when no person matches", async () => {
    await start();
    await typeAndAnswer("zz", "zz");
    expect(screen.getByRole("status")).toHaveTextContent("No people found");

    await user().keyboard("{ArrowDown}{Enter}");

    expectNothingPicked("zz");
  });

  it("keeps the search on Enter when the search fails", async () => {
    await start();
    await typeAndAnswer("zz", "zz", "failed");
    expect(screen.getByRole("status")).toHaveTextContent("Search failed. Try again.");

    await user().keyboard("{ArrowDown}{Enter}");

    expectNothingPicked("zz");
  });

  it("brings the suggestions back once the text is cleared, and picks nobody before they come back", async () => {
    await start();
    await typeAndAnswer("eve", "eve");

    await user().clear(searchField());
    await user().keyboard("{ArrowDown}{Enter}");
    expectNothingPicked("");

    letTheDebounceEnd();
    expect(highlighted()).toEqual([expect.stringContaining("Dan Ito")]);
    await user().keyboard("{Enter}");
    expect(picked.mock.calls).toEqual([[DAN]]);
  });

  it.each([
    ["a pending search", async () => user().keyboard("eve")],
    ["a highlighted result", async () => typeAndAnswer("eve", "eve")],
  ])("picks nobody when the focus leaves with %s", async (_case, reach) => {
    await start();
    await reach();

    await user().tab();

    expect(picked).not.toHaveBeenCalled();
  });

  it("picks nobody on hover or click while the results answer an older search, and picks a current result on click", async () => {
    await start();
    await typeAndAnswer("car", "car");
    const tryEveryOption = async () => {
      for (const option of screen.queryAllByRole("option")) {
        await user().hover(option);
        expect(highlighted()).toEqual([]);
        await user().click(option);
      }
    };

    await user().keyboard("o");
    await tryEveryOption();
    letTheDebounceEnd();
    await tryEveryOption();
    expectNothingPicked("caro");

    answer("caro");
    await user().click(screen.getByRole("option", { name: /^Caroline Fox/ }));
    expect(picked.mock.calls).toEqual([[CAROLINE]]);
  });

  it("keeps the list area as tall as the shown results while a refined search loads, then takes the new results", async () => {
    giveTheListAHeight();
    await start();
    await typeAndAnswer("car", "car");
    const holdsTheResultsHeight = () => {
      expect(screen.getByRole("status")).toHaveTextContent("Loading…");
      expect(screen.getByRole("status")).toHaveStyle({ minHeight: `${LIST_HEIGHT_PX}px` });
      expect(screen.queryByRole("listbox")).toBeNull();
    };

    await user().keyboard("o");
    holdsTheResultsHeight();
    letTheDebounceEnd();
    holdsTheResultsHeight();

    answer("caro");
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getAllByRole("option")).toHaveLength(2);
  });

  it("keeps the list area as tall as the suggestions while the first search loads, even as the admin types on", async () => {
    giveTheListAHeight();
    await start();
    const holdsTheSuggestionsHeight = () => {
      expect(screen.getByRole("status")).toHaveTextContent("Loading…");
      expect(screen.getByRole("status")).toHaveStyle({ minHeight: `${LIST_HEIGHT_PX}px` });
      expect(screen.queryByRole("listbox")).toBeNull();
    };

    await user().keyboard("c");
    holdsTheSuggestionsHeight();
    letTheDebounceEnd();
    holdsTheSuggestionsHeight();
    await user().keyboard("a");
    holdsTheSuggestionsHeight();
    letTheDebounceEnd();
    holdsTheSuggestionsHeight();

    answer("ca");
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getAllByRole("option")).toHaveLength(2);
  });

  it.each([
    ["results", "ca", "ca"],
    ["no match", "cax", "cax"],
  ])("keeps the answer for %s in place while the same search refetches", async (_case, keys, term) => {
    giveTheListAHeight();
    await start();
    await typeAndAnswer(keys, term);
    const shown = () => [screen.queryAllByRole("option").length, screen.queryByRole("status")?.style.minHeight ?? ""];
    const before = shown();

    search.refetching.add(term);
    answer(term);

    expect(shown()).toEqual(before);
  });

  it("gives the list area its natural height while a search loads after no results", async () => {
    giveTheListAHeight();
    await start();
    await typeAndAnswer("zz", "zz");

    await user().keyboard("z");

    expect(screen.getByRole("status")).toHaveTextContent("Loading…");
    expect(screen.getByRole("status").style.minHeight).toBe("");
    expect(screen.getByRole("listbox")).toBeInTheDocument();
  });

  it("highlights the first suggestion while no text is typed, and Enter picks it", async () => {
    await start();
    expect(highlighted()).toEqual([expect.stringContaining("Dan Ito")]);

    await user().keyboard("{Enter}");

    expect(picked.mock.calls).toEqual([[DAN]]);
  });
});

describe("the popup person picker", () => {
  it.each([
    ["a pending search", async () => user().keyboard("eve")],
    ["a highlighted result", async () => typeAndAnswer("eve", "eve")],
  ])("closes on Escape with %s and picks nobody", async (_case, reach) => {
    await MODES.popup.start();
    await reach();

    await user().keyboard("{Escape}");

    await waitFor(() => expect(MODES.popup.stillOpen()).toBe(false));
    expect(picked).not.toHaveBeenCalled();
  });
});

describe("the inline person picker", () => {
  it("leaves an excluded person out of the suggestions as well as the results", async () => {
    render(
      <PersonCombobox
        inline
        suggested={[CAROL, DAN].map((each) => ({ person: each, hasEmail: false, holds: false }))}
        exclude={[{ person_id: DAN.person_id.toUpperCase() }]}
        onPick={picked}
      />,
    );

    expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual([
      expect.stringContaining("Carol Chen"),
    ]);
  });
});
