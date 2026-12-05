// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

const nav = vi.hoisted(() => ({ slice: "", setSlice: vi.fn() }));

vi.mock("@/lib/portal/portal-nav", () => ({
  usePortalNavActions: () => ({ setSlice: nav.setSlice }),
  usePortalSlice: () => nav.slice,
}));

import { SliceSelect } from "./slice-select";

beforeEach(() => {
  nav.slice = "";
  nav.setSlice.mockReset();
});

describe("SliceSelect", () => {
  it("does not offer a choice when the roster supports none", () => {
    render(<SliceSelect dims={[]} />);
    const trigger = screen.getByLabelText("Cohort");
    expect(trigger).toBeDisabled();
    expect(trigger).toHaveAttribute(
      "title",
      expect.stringContaining("organization unit"),
    );
  });

  it("is a live control as soon as the roster supports one dimension", () => {
    render(<SliceSelect dims={[{ key: "division", label: "Division" }]} />);
    const trigger = screen.getByLabelText("Cohort");
    expect(trigger).not.toBeDisabled();
    expect(trigger).not.toHaveAttribute("title");
  });

  it.each(["team", "whole-team"])(
    "keeps a roster attribute keyed %s apart from the whole team",
    async (key) => {
      const dims = [{ key, label: "Team" }];
      const { unmount } = render(<SliceSelect dims={dims} />);

      await userEvent.click(screen.getByRole("combobox", { name: "Cohort" }));
      await userEvent.click(await screen.findByRole("option", { name: "Team" }));
      expect(nav.setSlice).toHaveBeenLastCalledWith(key);

      unmount();
      nav.slice = key;
      render(<SliceSelect dims={dims} />);
      const trigger = screen.getByRole("combobox", { name: "Cohort" });
      expect(trigger).toHaveTextContent("Team");
      expect(trigger).not.toHaveTextContent("Team (all)");
    },
  );
});
