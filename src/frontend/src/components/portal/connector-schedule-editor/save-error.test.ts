import { readFileSync } from "node:fs";
import { join } from "node:path";

import { expect, it } from "vitest";

import { ConnectorsApiError } from "@/api/connectors-client";
import i18n from "@/i18n";
import { saveError } from "./save-error";

const refusals = JSON.parse(
  readFileSync(
    join(
      __dirname,
      "../../../../../../tests/fixtures/connector-schedule-refusals.json"
    ),
    "utf8"
  )
) as Record<"busy" | "not_changed" | "not_in_use" | "no_default", string>;

const answer = (detail: string, reason?: string) =>
  new ConnectorsApiError(503, { detail, context: { reason } });

it.each([
  ["busy", "INSTANCE_BUSY", "not_changed"],
  ["not_changed", undefined, "not_changed"],
  ["not_in_use", undefined, "request_not_applied"],
  ["no_default", undefined, "reset_error"],
] as const)("knows the service refusal: %s", (refusal, reason, message) => {
  expect(saveError(answer(refusals[refusal], reason)).summary).toBe(
    i18n.t(`connectors.save_error.${message}`)
  );
});

it("sends the admin to the operator when the cluster refuses the schedule", () => {
  expect(saveError(answer(refusals.not_changed, "CLUSTER_REFUSED"))).toEqual({
    summary: "The schedule did not change. Ask your operator.",
    details: "",
  });
});

it.each([
  ["busy", "INSTANCE_BUSY", true],
  ["not_changed", undefined, false],
  ["not_in_use", undefined, false],
  ["no_default", undefined, true],
] as const)(
  "adds details to %s only when they say more",
  (refusal, reason, more) => {
    expect(saveError(answer(refusals[refusal], reason)).details).toBe(
      more ? refusals[refusal] : ""
    );
  }
);

it("shows any other service sentence as it is", () => {
  expect(saveError(answer("The connector was not found."))).toEqual({
    summary: "The connector was not found.",
    details: "",
  });
});
