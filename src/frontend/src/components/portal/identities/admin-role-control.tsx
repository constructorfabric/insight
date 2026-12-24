import { useState } from "react";
import { useTranslation } from "react-i18next";

import { DecisionConfirm } from "@/components/portal/identities/decision-confirm";
import { SectionLabel } from "@/components/portal/identities/panel-parts";
import { Badge, Button, Skeleton, toast } from "@gears-frontx/ui-kit";
import { apiErrorReason } from "@/lib/query-console/api-error";
import { useIsAdmin } from "@/queries/identity-me";
import { useGrantAdmin, usePersonAdminRole, useRevokeAdmin } from "@/queries/person-roles";

const REFUSALS = new Map([
  ["last_admin_protected", "identities.person.admin_last"],
  ["owner_keeps_admin", "identities.person.admin_owner"],
]);

type Change = "grant" | "revoke";

function refusalKey(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const body = (error as { body?: unknown }).body;
  if (typeof body !== "object" || body === null) return undefined;
  const context = (body as { context?: unknown }).context;
  if (typeof context !== "object" || context === null) return undefined;
  const { reason } = context as { reason?: unknown };
  return typeof reason === "string" ? REFUSALS.get(reason) : undefined;
}

function RoleSection({ children }: { children: React.ReactNode }) {
  const { t } = useTranslation();
  return (
    <section className="flex flex-col gap-2">
      <SectionLabel>{t("identities.person.role")}</SectionLabel>
      {children}
    </section>
  );
}

export function AdminRoleControl({ personId, name }: { personId: string; name: string }) {
  const { t } = useTranslation();
  const [confirming, setConfirming] = useState<Change | null>(null);
  const viewer = useIsAdmin();
  const held = usePersonAdminRole(viewer.isAdmin ? personId : null);
  const grant = useGrantAdmin(personId);
  const revoke = useRevokeAdmin(personId);
  const settled = confirming === (held.isAdmin ? "grant" : "revoke");
  // SAFETY: a confirm that no longer matches the role would grant or revoke a second time.
  if (settled && !held.isPending && !grant.isPending && !revoke.isPending) setConfirming(null);

  if (viewer.isError) {
    return (
      <RoleSection>
        <Button variant="ghost" size="sm" className="self-start" onClick={() => viewer.retry()}>
          {t("identities.person.admin_viewer_unknown")}
        </Button>
      </RoleSection>
    );
  }

  if (!viewer.isAdmin) return null;

  if (held.isUnknown) {
    return (
      <RoleSection>
        <p className="text-sm text-muted-foreground">{t("identities.person.admin_unknown")}</p>
      </RoleSection>
    );
  }

  const refusal = refusalKey(revoke.error);
  const failed = !refusal && (grant.isError || revoke.isError);
  const done = (title: string) => () => toast.add({ type: "success", title });
  const close = () => setConfirming(null);

  return (
    <RoleSection>
      {held.isPending ? (
        <Skeleton className="h-8 w-48" />
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          {held.isAdmin ? (
            <Badge variant="secondary">{t("identities.person.admin_badge")}</Badge>
          ) : (
            <span className="text-sm text-muted-foreground">{t("identities.person.admin_none")}</span>
          )}
          <Button
            variant="outline"
            size="sm"
            disabled={held.isAdmin ? revoke.isPending || held.personRoleId == null : grant.isPending}
            onClick={() => setConfirming(held.isAdmin ? "revoke" : "grant")}
          >
            {t(held.isAdmin ? "identities.person.admin_revoke" : "identities.person.admin_grant")}
          </Button>
        </div>
      )}
      {refusal ? (
        <p className="text-xs text-destructive">{t(refusal)}</p>
      ) : failed ? (
        <p className="text-xs text-destructive">
          {apiErrorReason(grant.error ?? revoke.error, t("identities.person.admin_failed"))}
        </p>
      ) : null}
      {confirming === "grant" ? (
        <DecisionConfirm
          onClose={close}
          title={t("identities.person.admin_grant_title", { name })}
          description={t("identities.person.admin_grant_description", { name })}
          confirmLabel={t("identities.person.admin_grant")}
          running={grant.isPending}
          onConfirm={() =>
            grant.mutate(undefined, {
              onSuccess: done(t("identities.person.admin_granted", { name })),
              onSettled: close,
            })
          }
        />
      ) : null}
      {confirming === "revoke" ? (
        <DecisionConfirm
          onClose={close}
          title={t("identities.person.admin_revoke_title", { name })}
          description={t("identities.person.admin_revoke_description", { name })}
          confirmLabel={t("identities.person.admin_revoke")}
          destructive
          running={revoke.isPending}
          confirmDisabled={!held.personRoleId}
          onConfirm={() => {
            if (!held.personRoleId) return;
            revoke.mutate(held.personRoleId, {
              onSuccess: done(t("identities.person.admin_revoked", { name })),
              onSettled: close,
            });
          }}
        />
      ) : null}
    </RoleSection>
  );
}
