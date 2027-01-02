// @vitest-environment jsdom
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type { CorrectionResponse } from "@/api/identity-client";

const hooks = vi.hoisted(() => ({
  toast: { add: vi.fn() },
  merge: { mutateAsync: vi.fn() },
  moving: {
    ready: true,
    failed: false,
    accounts: [] as unknown[],
    refetch: vi.fn(),
  },
  asked: [] as string[][],
}));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: hooks.toast,
}));
vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  useMergePersons: () => hooks.merge,
  usePersonAccountsMany: (ids: string[]) => {
    hooks.asked.push(ids);
    return hooks.moving;
  },
}));

import { MergeDialog } from "./merge-dialog";
import { toastsOf } from "@/test/toast";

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
const DAN = {
  person_id: "01900000-0000-7000-8000-0000000000d0",
  display_name: "Dan Ito",
  email: "dan.ito@example.com",
};

const ACCOUNT = {
  source: "github",
  source_id: "01900000-0000-7000-8000-00000000aa01",
  account_id: "dev-42",
  email: "dev42@example.com",
};

function account(id: string, source = "github") {
  return { ...ACCOUNT, source, account_id: id, email: `${id}@example.com` };
}

function applied(count: number): CorrectionResponse {
  return {
    applied: count,
    already_decided: 0,
    items: Array.from({ length: count }, (_, i) => ({
      ...account(`moved-${i}`),
      outcome: "applied",
    })),
  };
}

const confirm = () => screen.getByRole("button", { name: "Merge" });
const keep = (name: RegExp) => userEvent.click(screen.getByRole("radio", { name }));
const lastAsked = () => hooks.asked.at(-1) ?? [];

beforeEach(() => {
  hooks.toast.add.mockClear();
  hooks.moving.refetch.mockClear();
  hooks.moving.ready = true;
  hooks.moving.failed = false;
  hooks.moving.accounts = [ACCOUNT];
  hooks.merge.mutateAsync.mockReset();
  hooks.merge.mutateAsync.mockResolvedValue(applied(1));
  hooks.asked.length = 0;
});

describe("MergeDialog", () => {
  it("opens with nobody to keep and locks Merge until the admin chooses", async () => {
    const onClose = vi.fn();
    render(<MergeDialog people={[BOB, CAROL]} onClose={onClose} />);

    for (const radio of screen.getAllByRole("radio")) expect(radio).not.toBeChecked();
    expect(screen.getByText("Choose the person to keep.")).toBeInTheDocument();
    expect(confirm()).toBeDisabled();
    expect(lastAsked()).toEqual([]);

    await keep(/bob park/i);
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(lastAsked()).toEqual([CAROL.person_id]);
    await userEvent.click(confirm());

    expect(hooks.merge.mutateAsync).toHaveBeenCalledWith({
      source_person_id: CAROL.person_id,
      target_person_id: BOB.person_id,
    });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("names the kept person once the merge is done", async () => {
    const onMerged = vi.fn();
    render(<MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} onMerged={onMerged} />);

    await userEvent.click(screen.getByRole("radio", { name: /carol chen/i }));
    await userEvent.click(confirm());

    expect(onMerged).toHaveBeenCalledWith(CAROL);
  });

  it("merges into whichever person the admin chooses to keep", async () => {
    render(<MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />);

    await userEvent.click(screen.getByRole("radio", { name: /carol chen/i }));

    expect(lastAsked()).toEqual([BOB.person_id]);
    expect(screen.getByText("1 account moves to Carol Chen:")).toBeInTheDocument();
    await userEvent.click(confirm());
    expect(hooks.merge.mutateAsync).toHaveBeenCalledWith({
      source_person_id: BOB.person_id,
      target_person_id: CAROL.person_id,
    });
  });

  it("says a merge cannot be undone", () => {
    render(<MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />);

    expect(screen.getByRole("alertdialog")).toHaveTextContent(/cannot undo a merge/i);
  });

  it("shows how many accounts move, and names them", async () => {
    hooks.moving.accounts = [account("a1"), account("a2", "gitlab")];
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("2 accounts move to Bob Park:")).toBeInTheDocument();
    expect(within(dialog).getByText(/github · a1@example\.com/)).toBeInTheDocument();
    expect(within(dialog).getByText(/gitlab · a2@example\.com/)).toBeInTheDocument();
  });

  it.each([
    ["the job title", { job_title: "Designer" }, { job_title: "Engineer" }, "Bob Park (Designer)"],
    ["the email when the job titles match", { job_title: "Engineer" }, { job_title: "Engineer" }, "Bob Park (bob.park@example.com)"],
  ])("tells the kept person from a namesake by %s", async (_case, kept, other, name) => {
    const twin = { ...CAROL, display_name: "Bob Park", ...other };
    render(<MergeDialog people={[{ ...BOB, ...kept }, twin]} onClose={vi.fn()} />);
    await userEvent.click(screen.getAllByRole("radio")[0]!);

    expect(screen.getByText(`1 account moves to ${name}:`)).toBeInTheDocument();
  });

  it("names the first five accounts and says how many more there are", async () => {
    hooks.moving.accounts = Array.from({ length: 7 }, (_, i) => account(`a${i}`));
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    expect(screen.getByText("7 accounts move to Bob Park:")).toBeInTheDocument();
    expect(screen.getByText(/github · a4@example\.com/)).toBeInTheDocument();
    expect(screen.queryByText(/github · a5@example\.com/)).not.toBeInTheDocument();
    expect(screen.getByText(/and 2 more/i)).toBeInTheDocument();
  });

  it("locks confirm until every read of what moves has landed", async () => {
    hooks.moving.ready = false;
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    expect(confirm()).toBeDisabled();
    expect(screen.getByText(/counting the accounts/i)).toBeInTheDocument();
  });

  it("locks confirm when nothing would move at all", async () => {
    hooks.moving.accounts = [];
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    expect(confirm()).toBeDisabled();
    expect(screen.getByText("0 accounts move to Bob Park:")).toBeInTheDocument();
  });

  it("a failed preview blocks the merge and offers a retry, not a zero-account lie", async () => {
    hooks.moving.failed = true;
    hooks.moving.ready = false;
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    expect(confirm()).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(hooks.moving.refetch).toHaveBeenCalledOnce();
  });

  it("leaves an unticked person's accounts where they are", async () => {
    const onClose = vi.fn();
    render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={onClose} />,
    );
    await keep(/bob park/i);

    await userEvent.click(screen.getByRole("checkbox", { name: /dan ito/i }));
    expect(lastAsked()).toEqual([CAROL.person_id]);

    await userEvent.click(confirm());

    expect(hooks.merge.mutateAsync).toHaveBeenCalledOnce();
    expect(hooks.merge.mutateAsync).toHaveBeenCalledWith({
      source_person_id: CAROL.person_id,
      target_person_id: BOB.person_id,
    });
  });

  it("has nothing to confirm once every person is unticked", async () => {
    render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    await userEvent.click(screen.getByRole("checkbox", { name: /carol chen/i }));
    await userEvent.click(screen.getByRole("checkbox", { name: /dan ito/i }));

    expect(confirm()).toBeDisabled();
    expect(screen.getByText(/select at least one person to merge/i)).toBeInTheDocument();
  });

  it("issues one call per ticked person, all into the survivor", async () => {
    const onClose = vi.fn();
    render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={onClose} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(hooks.merge.mutateAsync).toHaveBeenCalledTimes(2);
    expect(hooks.merge.mutateAsync).toHaveBeenNthCalledWith(1, {
      source_person_id: CAROL.person_id,
      target_person_id: BOB.person_id,
    });
    expect(hooks.merge.mutateAsync).toHaveBeenNthCalledWith(2, {
      source_person_id: DAN.person_id,
      target_person_id: BOB.person_id,
    });
    expect(toastsOf(hooks.toast.add, "success")).toContainEqual(expect.objectContaining({ title: "2 accounts moved to Bob Park" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("stops at the first failure instead of carrying on down the list", async () => {
    const { IdentityApiError } = await import("@/api/identity-client");
    hooks.merge.mutateAsync
      .mockResolvedValueOnce(applied(1))
      .mockRejectedValueOnce(
        new IdentityApiError(400, {
          context: {
            field_violations: [
              { field: "source_person_id", description: "person not found" },
            ],
          },
        }),
      )
      .mockResolvedValueOnce(applied(1));
    const onClose = vi.fn();
    const EVE = {
      person_id: "01900000-0000-7000-8000-0000000000e0",
      display_name: "Eve Ng",
    };
    render(
      <MergeDialog people={[BOB, CAROL, DAN, EVE]} onClose={onClose} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(hooks.merge.mutateAsync).toHaveBeenCalledTimes(2);
    expect(hooks.merge.mutateAsync).not.toHaveBeenCalledWith({
      source_person_id: EVE.person_id,
      target_person_id: BOB.person_id,
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(toastsOf(hooks.toast.add, "success")).toHaveLength(0);
  });

  it("reports a mid-sequence failure by toast, naming what did move", async () => {
    const { IdentityApiError } = await import("@/api/identity-client");
    hooks.merge.mutateAsync
      .mockResolvedValueOnce(applied(2))
      .mockRejectedValueOnce(
        new IdentityApiError(400, {
          context: {
            field_violations: [
              { field: "source_person_id", description: "person not found" },
            ],
          },
        }),
      );
    render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(screen.getByText("person not found")).toBeInTheDocument();
    expect(toastsOf(hooks.toast.add, "error")).toContainEqual(expect.objectContaining({ title: "person not found", description: "2 accounts changed before the stop." }));
  });

  it("names what had already moved when a later call is refused", async () => {
    hooks.merge.mutateAsync
      .mockResolvedValueOnce(applied(2))
      .mockResolvedValueOnce({
        applied: 0,
        already_decided: 0,
        items: [{ ...ACCOUNT, outcome: "refused" }],
      } satisfies CorrectionResponse);
    render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(screen.getByText(/1 account was refused/i)).toBeInTheDocument();
    expect(toastsOf(hooks.toast.add, "error")).toEqual([
      expect.objectContaining({
        title: "1 account was refused. It stays with its person.",
        description: "2 accounts changed before the stop.",
      }),
    ]);
  });

  it("still reports a failure by toast once the dialog is gone", async () => {
    const { IdentityApiError } = await import("@/api/identity-client");
    let landFirst: (result: CorrectionResponse) => void = () => {};
    hooks.merge.mutateAsync
      .mockImplementationOnce(
        () =>
          new Promise<CorrectionResponse>((resolve) => (landFirst = resolve)),
      )
      .mockRejectedValueOnce(
        new IdentityApiError(400, {
          context: {
            field_violations: [
              { field: "source_person_id", description: "person not found" },
            ],
          },
        }),
      );
    const view = render(
      <MergeDialog people={[BOB, CAROL, DAN]} onClose={vi.fn()} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());
    view.unmount();
    landFirst(applied(2));

    await waitFor(() =>
      expect(toastsOf(hooks.toast.add, "error")).toEqual([
        expect.objectContaining({
          title: "person not found",
          description: "2 accounts changed before the stop.",
        }),
      ]),
    );
  });

  it("reports a refusal by toast and keeps the dialog open", async () => {
    hooks.merge.mutateAsync.mockResolvedValue({
      applied: 0,
      already_decided: 0,
      items: [{ ...ACCOUNT, outcome: "refused" }],
    } satisfies CorrectionResponse);
    const onClose = vi.fn();
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={onClose} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(screen.getByText(/1 account was refused/i)).toBeInTheDocument();
    expect(toastsOf(hooks.toast.add, "error")).toHaveLength(1);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("does not close over an outcome it does not recognise", async () => {
    hooks.merge.mutateAsync.mockResolvedValue({
      applied: 1,
      already_decided: 0,
      items: [
        { ...account("a1"), outcome: "applied" },
        { ...account("a2"), outcome: "ambiguous_value" },
      ],
    } satisfies CorrectionResponse);
    const onClose = vi.fn();
    render(
      <MergeDialog people={[BOB, CAROL]} onClose={onClose} />,
    );
    await keep(/bob park/i);

    await userEvent.click(confirm());

    expect(onClose).not.toHaveBeenCalled();
    expect(toastsOf(hooks.toast.add, "success")).toHaveLength(0);
    expect(toastsOf(hooks.toast.add, "error")).toHaveLength(1);
  });
});
