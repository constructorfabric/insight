import { expect, it } from "vitest";

import { ConnectorsApiError } from "@/api/connectors-client";
import i18n from "@/i18n";
import { saveError } from "./save-error";
import refusals from "./service-refusals.json";

const answer = (detail: string) => new ConnectorsApiError(503, { detail });

it.each([
  [refusals.busy, "not_changed"],
  [refusals.not_changed, "not_changed"],
  [refusals.not_in_use, "request_not_applied"],
  [refusals.no_default, "reset_error"],
])("knows the service refusal: %s", (detail, message) => {
  expect(saveError(answer(detail))).toBe(
    i18n.t(`connectors.save_error.${message}`)
  );
});

it("shows any other service sentence as it is", () => {
  expect(saveError(answer("The connector was not found."))).toBe(
    "The connector was not found."
  );
});
