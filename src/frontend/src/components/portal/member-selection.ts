import type { MembersGridMember } from "@/components/widgets/dashboard/members-grid";

export type MemberSelection =
  | { kind: "all" }
  | { kind: "selected"; ids: ReadonlySet<string> };

type Members = readonly Pick<MembersGridMember, "entityId">[];

export function selectedMembers(
  members: readonly MembersGridMember[],
  selection: MemberSelection,
): MembersGridMember[] {
  if (selection.kind === "all") return [...members];
  return members.filter((member) => selection.ids.has(member.entityId));
}

export function selectionFromParam(param: string | undefined, members: Members): MemberSelection {
  if (param === undefined) return { kind: "all" };
  if (param === "none") return { kind: "selected", ids: new Set() };

  const without = param.startsWith("-");
  const named = new Set(param.slice(without ? 1 : 0).split(","));
  const known = members.map((member) => member.entityId).filter((id) => named.has(id));
  if (known.length === 0) return { kind: "all" };
  if (!without) return { kind: "selected", ids: new Set(known) };

  return {
    kind: "selected",
    ids: new Set(members.map((member) => member.entityId).filter((id) => !named.has(id))),
  };
}

export function paramFromSelection(
  selection: MemberSelection,
  members: Members,
): string | undefined {
  if (selection.kind === "all") return undefined;
  if (selection.ids.size === 0) return "none";

  const removed = members
    .map((member) => member.entityId)
    .filter((id) => !selection.ids.has(id));
  if (removed.length === 0) return undefined;
  return removed.length < selection.ids.size
    ? `-${removed.join(",")}`
    : [...selection.ids].join(",");
}
