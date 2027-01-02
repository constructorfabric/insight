interface LabelledAccount {
  account_id: string;
  email?: string | null;
  username?: string | null;
  display_name?: string | null;
}

export function accountLabel(account: LabelledAccount): string {
  return (
    account.email?.trim() ||
    account.username?.trim() ||
    account.display_name?.trim() ||
    account.account_id
  );
}

export function sourceLabel(account: { source: string; account_id: string }): string {
  return `${account.source} · ${account.account_id}`;
}

export function isInactive(account: { status?: string | null }): boolean {
  const status = account.status?.trim().toLowerCase();
  return Boolean(status) && status !== "active";
}
