// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { PersonSearchResponse } from "@/api/identity-client";

const list = vi.hoisted(() => ({
  q: "",
  intent: "browse" as "browse" | "match",
  state: {
    data: undefined as { pages: PersonSearchResponse[] } | undefined,
    isFetching: false,
    isFetchingNextPage: false,
    isPlaceholderData: false,
    isError: false,
    hasNextPage: false,
    fetchNextPage: vi.fn(),
  },
}));
vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  usePersonList: (q: string, intent: "browse" | "match" = "browse") => {
    list.q = q;
    list.intent = intent;
    return list.state;
  },
}));
vi.mock("@/hooks/use-debounced-value", () => ({
  useDebouncedValue: <T,>(value: T) => value,
}));

import { MAX_SEARCH_CHARS } from "@/queries/identity-resolution";
import { scrollEndIntoView } from "@/test/intersection-observer";

import { PersonPicker } from "./person-picker";

const BOB = {
  person_id: "01900000-0000-7000-8000-0000000000b0",
  display_name: "Bob Park",
  email: "bob.park@example.com",
};
const CAROL = {
  person_id: "01900000-0000-7000-8000-0000000000c0",
  display_name: "Carol Chen",
  email: "carol.chen@example.com",
};

function page(items: PersonSearchResponse["items"]): PersonSearchResponse {
  return { items };
}

beforeEach(() => {
  list.q = "";
  list.intent = "browse";
  list.state = {
    data: undefined,
    isFetching: false,
    isFetchingNextPage: false,
    isPlaceholderData: false,
    isError: false,
    hasNextPage: false,
    fetchNextPage: vi.fn(),
  };
});

describe("PersonPicker", () => {
  it("names each person by name, title and email, never by person id", async () => {
    list.state.data = { pages: [page([{ ...BOB, job_title: "Engineer" }])] };
    render(<PersonPicker onPick={vi.fn()} />);

    await userEvent.type(screen.getByRole("searchbox"), "bob");

    const result = screen.getByRole("button", { name: /bob park/i });
    expect(result).toHaveTextContent("Bob Park");
    expect(result).toHaveTextContent("Engineer · bob.park@example.com");
    expect(document.body).not.toHaveTextContent(BOB.person_id);
  });

  it("keeps the whole result row one focus stop, marks included", async () => {
    list.state.data = { pages: [page([{ ...BOB, provisional: true }])] };
    render(<PersonPicker onPick={vi.fn()} />);

    await userEvent.type(screen.getByRole("searchbox"), "bob");

    const result = screen.getByRole("button", { name: /bob park/i });
    expect(result).toHaveTextContent(/unconfirmed/i);
    expect(result.querySelectorAll("[tabindex], button, a, input")).toHaveLength(0);
  });

  it("stops at the length the service accepts", () => {
    render(<PersonPicker onPick={vi.fn()} />);

    expect(screen.getByRole("searchbox")).toHaveAttribute(
      "maxlength",
      String(MAX_SEARCH_CHARS),
    );
  });

  it.each(["b", "bob p"])("searches as soon as %j is typed", async (typed) => {
    list.state.data = { pages: [page([BOB])] };
    render(<PersonPicker onPick={vi.fn()} />);

    await userEvent.type(screen.getByRole("searchbox"), typed);

    expect(screen.getByText("Bob Park")).toBeInTheDocument();
  });

  it("offers only the persons the caller allows, whatever the case of their id", async () => {
    list.state.data = { pages: [page([BOB, CAROL])] };
    render(
      <PersonPicker
        onPick={vi.fn()}
        onlyIds={new Set([BOB.person_id.toLowerCase()])}
      />,
    );
    await userEvent.type(screen.getByRole("searchbox"), "b");

    expect(screen.getByText("Bob Park")).toBeInTheDocument();
    expect(screen.queryByText("Carol Chen")).not.toBeInTheDocument();
  });

  it("matches an allowed id listed in capitals", async () => {
    list.state.data = {
      pages: [page([{ ...BOB, person_id: BOB.person_id.toUpperCase() }])],
    };
    render(
      <PersonPicker
        onPick={vi.fn()}
        onlyIds={new Set([BOB.person_id])}
      />,
    );
    await userEvent.type(screen.getByRole("searchbox"), "b");

    expect(screen.getByText("Bob Park")).toBeInTheDocument();
  });

  it("hands the picked person to the caller and fires nothing else", async () => {
    list.state.data = { pages: [page([BOB])] };
    const onPick = vi.fn();
    render(<PersonPicker onPick={onPick} />);

    await userEvent.type(screen.getByRole("searchbox"), "bob");
    await userEvent.click(screen.getByRole("button", { name: /bob park/i }));

    expect(onPick).toHaveBeenCalledWith(BOB);
  });

  it("marks the list as busy while it answers the previous term", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.isPlaceholderData = true;
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    expect(screen.getByRole("list")).toHaveAttribute("aria-busy", "true");
  });

  it("still picks a row while the list is one term behind", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.isPlaceholderData = true;
    const onPick = vi.fn();
    render(<PersonPicker onPick={onPick} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    await userEvent.click(screen.getByRole("button", { name: /bob park/i }));

    expect(onPick).toHaveBeenCalledWith(BOB);
  });

  it("drops the busy mark once the rows answer the field", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.isPlaceholderData = false;
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    expect(screen.getByRole("list")).toHaveAttribute("aria-busy", "false");
  });

  it("leaves out an excluded person whatever the case of their id", async () => {
    list.state.data = { pages: [page([BOB, CAROL])] };
    render(<PersonPicker onPick={vi.fn()} excludeIds={[CAROL.person_id.toUpperCase()]} />);

    await userEvent.type(screen.getByRole("searchbox"), "c");

    expect(screen.getByText("Bob Park")).toBeInTheDocument();
    expect(screen.queryByText("Carol Chen")).not.toBeInTheDocument();
  });

  it("does not repeat persons the panel already shows", async () => {
    list.state.data = { pages: [page([BOB, CAROL])] };
    render(<PersonPicker onPick={vi.fn()} excludeIds={[BOB.person_id]} />);

    await userEvent.type(screen.getByRole("searchbox"), "park");

    expect(screen.getByText("Carol Chen")).toBeInTheDocument();
    expect(screen.queryByText("Bob Park")).not.toBeInTheDocument();
  });

  it("shows every page fetched so far as one list", async () => {
    list.state.data = { pages: [page([BOB]), page([CAROL])] };
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    expect(screen.getByText("Bob Park")).toBeInTheDocument();
    expect(screen.getByText("Carol Chen")).toBeInTheDocument();
  });

  it("asks for the next page when the end of the list comes into view", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.hasNextPage = true;
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    scrollEndIntoView();

    expect(list.state.fetchNextPage).toHaveBeenCalled();
  });

  it("asks once, not once per frame, while a page is already in flight", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.hasNextPage = true;
    list.state.isFetchingNextPage = true;
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    scrollEndIntoView();
    scrollEndIntoView();

    expect(list.state.fetchNextPage).not.toHaveBeenCalled();
  });

  it("still reaches the next page when every row of this one was excluded", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.hasNextPage = true;
    render(<PersonPicker onPick={vi.fn()} excludeIds={[BOB.person_id]} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    scrollEndIntoView();

    expect(list.state.fetchNextPage).toHaveBeenCalled();
  });

  it("stops asking once the listing says there is no next page", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.hasNextPage = false;
    render(<PersonPicker onPick={vi.fn()} />);
    await userEvent.type(screen.getByRole("searchbox"), "b");

    scrollEndIntoView();

    expect(list.state.fetchNextPage).not.toHaveBeenCalled();
  });

  it("shows nothing where an empty field means matches, even with rows in hand", () => {
    list.state.data = { pages: [page([BOB, CAROL])] };
    list.state.hasNextPage = true;

    render(<PersonPicker onPick={vi.fn()} />);

    expect(screen.queryByText("Bob Park")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /show more/i }),
    ).not.toBeInTheDocument();
  });

  it("still searches once terms are typed into that same field", async () => {
    list.state.data = { pages: [page([BOB])] };
    render(<PersonPicker onPick={vi.fn()} />);

    await userEvent.type(screen.getByRole("searchbox"), "iva example");

    expect(list.q).toBe("iva example");
    expect(list.intent).toBe("match");
    expect(screen.getByText("Bob Park")).toBeInTheDocument();
  });

  it("offers the next page instead of claiming nobody matches", async () => {
    list.state.data = { pages: [page([BOB])] };
    list.state.hasNextPage = true;
    render(<PersonPicker onPick={vi.fn()} excludeIds={[BOB.person_id]} />);

    await userEvent.type(screen.getByRole("searchbox"), "park");

    expect(screen.queryByText(/nobody matches/i)).not.toBeInTheDocument();
    scrollEndIntoView();
    expect(list.state.fetchNextPage).toHaveBeenCalled();
  });
});
