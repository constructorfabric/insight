import { createFileRoute, redirect } from "@tanstack/react-router";

export const Route = createFileRoute("/_shell/manage/identities/accounts/")({
  beforeLoad: ({ search }) => {
    throw redirect({ to: "/manage/identities/$mode", params: { mode: "find" }, search, replace: true });
  },
});
