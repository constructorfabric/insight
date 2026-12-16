// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { AccountBinding } from "@/api/identity-client";

const binding = vi.hoisted(() => ({
  q: {
    data: undefined as AccountBinding | undefined,
    isLoading: false,
    isError: false,
    refetch: vi.fn(),
  },
}));
vi.mock("@/queries/identity-resolution", () => ({
  useAccountBinding: () => binding.q,
}));

import { AccountHistory } from "./account-history";

const REF = {
  source: "github",
  source_id: "01900000-0000-7000-8000-00000000aa01",
  account_id: "dev-42",
};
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

function bound(over: Partial<AccountBinding> = {}): AccountBinding {
  return { ...REF, person_id: BOB.person_id, history: [], ...over };
}

beforeEach(() => {
  binding.q.data = undefined;
  binding.q.isLoading = false;
  binding.q.isError = false;
  binding.q.refetch.mockClear();
});

describe("AccountHistory", () => {
  it("says so when no decision was made yet", () => {
    binding.q.data = bound();
    render(<AccountHistory accountRef={REF} known={[]} />);

    expect(screen.getByText("No decisions yet.")).toBeInTheDocument();
  });

  it("offers a retry when the history did not load", async () => {
    binding.q.isError = true;
    render(<AccountHistory accountRef={REF} known={[]} />);

    expect(screen.getByText(/history of this account did not load/i)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /retry/i }));
    expect(binding.q.refetch).toHaveBeenCalled();
  });

  it("shows the person id only when the person has no name", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: "01900000-0000-7000-8000-0000000000d0",
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "roster-mint",
          recorded_at: "2026-07-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText("01900000-0000-7000-8000-0000000000d0")).toBeInTheDocument();
  });
  it("names known verbs and passes unknown reasons through verbatim", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: "x",
          by_operator: true,
          reason: "operator-merge",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
        {
          person_id: BOB.person_id,
          author_person_id: "y",
          by_operator: false,
          reason: "seed-backfill",
          recorded_at: "2026-07-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText("Merged")).toBeInTheDocument();
    expect(screen.getByText("seed-backfill")).toBeInTheDocument();
    expect(screen.getByText(/by an admin/i)).toBeInTheDocument();
    expect(screen.getByText(/\d+ Aug 2026, \d\d:\d\d/)).toBeInTheDocument();
    expect(screen.getAllByText(/ago\)$/i).length).toBeGreaterThan(0);
    expect(screen.getAllByText("Bob Park").length).toBeGreaterThan(0);
    expect(screen.queryByText(BOB.person_id)).not.toBeInTheDocument();
  });

  it("says what a reasonless entry did instead of rendering a blank label", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText(/^assigned$/i)).toBeInTheDocument();
    expect(screen.getByText(/automatically/i)).toBeInTheDocument();
  });

  it("names the first-sign-in provisioning reason", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "login-bootstrap",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText(/first sign-in/i)).toBeInTheDocument();
    expect(screen.queryByText("login-bootstrap")).not.toBeInTheDocument();
  });

  it("names the roster-mint reason", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "roster-mint",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText(/added from the roster/i)).toBeInTheDocument();
    expect(screen.queryByText("roster-mint")).not.toBeInTheDocument();
  });

  it("carries the comment onto the decision it explains, without a row for the call", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: CAROL.person_id,
          author: CAROL,
          by_operator: true,
          reason: "operator-merge",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
      ],
      operations: [
        {
          operation_id: "01900000-0000-7000-8000-0000000000f1",
          verb: "operator-merge",
          author_person_id: CAROL.person_id,
          author: CAROL,
          comment: "Same person — confirmed with HR.",
          accounts_touched: 12,
          outcome: "applied",
          recorded_at: "2026-08-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText(/same person — confirmed with HR/i)).toBeInTheDocument();
    expect(screen.getAllByText(/Carol Chen/).length).toBeGreaterThan(0);
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.queryByText(/12 accounts/i)).not.toBeInTheDocument();
    expect(screen.queryByText("applied")).not.toBeInTheDocument();
  });

  it.each([
    ["auto-seed-link", /matched by email/i],
    ["auto-seed-employee-id-link", /matched by employee id/i],
  ])("names the automatic match %s instead of printing its code", (reason, label) => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason,
          recorded_at: "2026-07-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText(label)).toBeInTheDocument();
    expect(screen.queryByText(reason)).not.toBeInTheDocument();
  });

  it("names the person an entry points at, candidate or not", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: CAROL.person_id,
          person: CAROL,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "",
          recorded_at: "2026-07-01T10:15:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    expect(screen.getByText("Carol Chen")).toBeInTheDocument();
  });

  it("reads newest first, and lists no event for a call that moved nothing here", () => {
    binding.q.data = bound({
      history: [
        {
          person_id: BOB.person_id,
          author_person_id: CAROL.person_id,
          by_operator: true,
          reason: "operator-bind",
          recorded_at: "2026-08-10T10:00:00.000000",
        },
        {
          person_id: BOB.person_id,
          author_person_id: "00000000-0000-0000-0000-000000000000",
          by_operator: false,
          reason: "",
          recorded_at: "2026-07-01T10:00:00.000000",
        },
      ],
      operations: [
        {
          operation_id: "01900000-0000-7000-8000-0000000000f1",
          verb: "operator-detach",
          author_person_id: CAROL.person_id,
          author: CAROL,
          comment: null,
          accounts_touched: 1,
          outcome: "applied",
          recorded_at: "2026-07-20T10:00:00.000000",
        },
      ],
    });
    render(<AccountHistory accountRef={REF} known={[BOB]} />);

    const texts = screen
      .getAllByRole("listitem")
      .map((row) => row.textContent ?? "");
    expect(texts).toHaveLength(2);
    expect(texts[0]).toMatch(/by an admin/);
    expect(texts[1]).toMatch(/automatically/);
    expect(texts.join(" ")).not.toMatch(/separate person/);
  });
});
