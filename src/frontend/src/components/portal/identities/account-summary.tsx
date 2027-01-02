import { useTranslation } from "react-i18next";

import type { AccountMatch } from "@/api/identity-client";
import { ItemActions, ItemContent, ItemDescription, ItemTitle } from "@gears-frontx/ui-kit";
import { accountLabel, sourceLabel } from "@/lib/identities/account-display";
import { personName } from "@/lib/identities/person-display";

export function AccountSummary({ account }: { account: AccountMatch }) {
  const { t } = useTranslation();
  const holder = account.person
    ? (personName(account.person) ?? t("identities.person.unnamed"))
    : account.excluded
      ? t("identities.accounts.not_a_person")
      : t("identities.accounts.no_person");

  return (
    <>
      <ItemContent>
        <ItemTitle>{accountLabel(account)}</ItemTitle>
        <ItemDescription lineClamp="none" className="truncate">
          {sourceLabel(account)}
        </ItemDescription>
      </ItemContent>
      <ItemActions className="max-w-[40%]">
        <span className="truncate text-xs text-muted-foreground">{holder}</span>
      </ItemActions>
    </>
  );
}
