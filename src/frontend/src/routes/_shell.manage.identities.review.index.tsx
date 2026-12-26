import { createFileRoute, redirect } from "@tanstack/react-router";

export const Route = createFileRoute("/_shell/manage/identities/review/")({
  beforeLoad: ({ search }) => {
    throw redirect({ to: "/manage/identities", search, replace: true });
  },
});
