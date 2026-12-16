export const REVIEW_KINDS = ["all", "email_conflict", "confirm", "no_match"] as const;

export type ReviewKind = (typeof REVIEW_KINDS)[number];

export function parseReviewKind(value: string | undefined): ReviewKind {
  return REVIEW_KINDS.find((kind) => kind === value) ?? "all";
}
