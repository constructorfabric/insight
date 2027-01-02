export type AuthStatus = "loading" | "authenticated" | "unauthenticated";

export type TenantNav = {
  hide?: readonly string[];
  planned?: readonly string[];
};

export type Session = {
  personId: string;
  email: string;
  tenantId: string;
  roles: string[];
  csrfToken: string;
  expiresAt: number | null;
  refreshAt: number | null;
  impersonatorEmail: string | null;
  tenantDisplayName?: string;
  tenantNav?: TenantNav;
};

export type AuthSnapshot =
  | { status: "authenticated"; session: Session }
  | { status: "loading" | "unauthenticated"; session: null };
