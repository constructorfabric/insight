import { authStore } from "./auth-store";
import type { Session, TenantNav } from "./types";

export function unixSeconds(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? value
    : null;
}

const REQUEST_TIMEOUT_MS = 10_000;

function stringList(value: unknown): readonly string[] | undefined {
  if (!Array.isArray(value)) return undefined;
  return value.filter((entry): entry is string => typeof entry === "string");
}

export function tenantNav(settings: unknown): TenantNav | undefined {
  const nav = (settings as { frontend?: { nav?: unknown } } | null)?.frontend
    ?.nav as { hide?: unknown; planned?: unknown } | null | undefined;
  if (nav == null || typeof nav !== "object") return undefined;
  const hide = stringList(nav.hide);
  const planned = stringList(nav.planned);
  if (!hide && !planned) return undefined;
  return {
    ...(hide ? { hide } : {}),
    ...(planned ? { planned } : {}),
  };
}

export async function loadSession(): Promise<Session | null> {
  try {
    const res = await fetch("/auth/me", {
      credentials: "include",
      headers: { Accept: "application/json" },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
    if (!res.ok) {
      authStore.setUnauthenticated();
      return null;
    }
    const body = (await res.json()) as {
      user?: string;
      email?: string;
      tenant_id?: string;
      roles?: string[];
      csrf_token?: string;
      expires_at?: number;
      refresh_at?: number;
      impersonator_email?: string;
      tenant_display_name?: string;
      tenant_settings?: unknown;
    };
    if (!body.csrf_token) {
      console.warn(
        "/auth/me returned no csrf_token; treating as unauthenticated"
      );
      authStore.setUnauthenticated();
      return null;
    }
    const session: Session = {
      personId: body.user ?? "",
      email: body.email ?? "",
      tenantId: body.tenant_id ?? "",
      roles: body.roles ?? [],
      csrfToken: body.csrf_token,
      expiresAt: unixSeconds(body.expires_at),
      refreshAt: unixSeconds(body.refresh_at),
      impersonatorEmail: body.impersonator_email || null,
      tenantDisplayName: body.tenant_display_name?.trim() || undefined,
      tenantNav: tenantNav(body.tenant_settings),
    };
    authStore.setAuthenticated(session);
    return session;
  } catch {
    authStore.setUnauthenticated();
    return null;
  }
}
