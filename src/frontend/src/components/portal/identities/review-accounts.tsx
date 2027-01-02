import { ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { AttentionItem, PersonSummary } from "@/api/identity-client";
import { AccountHistory } from "@/components/portal/identities/account-history";
import { SectionLabel } from "@/components/portal/identities/panel-parts";
import {
  Badge,
  Button,
  Checkbox,
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@gears-frontx/ui-kit";
import { isInactive, sourceLabel } from "@/lib/identities/account-display";
import { accountKey } from "@/lib/identities/account-key";
import { cn } from "@/lib/utils";

export function ReviewAccounts({
  accounts,
  byEmail,
  people,
  unchecked,
  onToggle,
}: {
  accounts: readonly AttentionItem[];
  byEmail: boolean;
  people: readonly PersonSummary[];
  unchecked: ReadonlySet<string>;
  onToggle: (key: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <section className="flex flex-col gap-2">
      <SectionLabel>
        {byEmail ? t("identities.review.accounts_email") : t("identities.review.single_account")}
      </SectionLabel>
      <ul className="flex flex-col gap-2">
        {accounts.map((account) => {
          const key = accountKey(account);
          const checked = !unchecked.has(key);
          return (
            <AccountLine
              key={key}
              account={account}
              people={people}
              // SAFETY: an untick outlives a refetch that leaves the account alone, so its checkbox stays to show and undo it.
              tickable={accounts.length > 1 || !checked}
              checked={checked}
              onToggle={() => onToggle(key)}
            />
          );
        })}
      </ul>
    </section>
  );
}

function plain(value: string): string {
  return value.replace(/[^\p{L}\p{N}]/gu, "").toLowerCase();
}

function AccountLine({
  account,
  people,
  tickable,
  checked,
  onToggle,
}: {
  account: AttentionItem;
  people: readonly PersonSummary[];
  tickable: boolean;
  checked: boolean;
  onToggle: () => void;
}) {
  const { t } = useTranslation();
  const label = sourceLabel(account);
  const names = [...new Set([account.username?.trim(), account.display_name?.trim()])].filter(
    (name) => name && plain(name) !== plain(account.account_id),
  );
  const facts = [
    ...names,
    account.job_title?.trim(),
    account.department?.trim(),
    account.manager_email
      ? t("identities.review.reports_to", { manager: account.manager_email })
      : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <li className="rounded-md border">
      <Collapsible>
        <div className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 px-2 py-1">
          {tickable ? (
            <Checkbox
              className="row-start-1"
              checked={checked}
              onCheckedChange={onToggle}
              aria-label={t("identities.review.include", { label })}
            />
          ) : null}
          <span className="col-start-2 row-start-1 flex min-w-0 items-center gap-2">
            <span className="truncate text-sm font-medium select-text">{label}</span>
            {isInactive(account) ? (
              <Badge variant="outline">{t("identities.review.inactive")}</Badge>
            ) : null}
          </span>
          {facts ? (
            <span className="col-start-2 row-start-2 truncate pb-1 text-xs text-muted-foreground select-text">
              {facts}
            </span>
          ) : null}
          <CollapsibleTrigger
            className="col-start-3 row-start-1 w-auto text-xs"
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                end={<ChevronDown aria-hidden />}
              />
            }
          >
            {t("identities.review.history")}
          </CollapsibleTrigger>
        </div>
        <CollapsibleContent>
          {/* INVARIANT: the start padding puts the history under the account label: the padding, the first column and its gap. */}
          <div className={cn("pe-2 pb-2", tickable ? "ps-8" : "ps-4")}>
            <AccountHistory accountRef={account} known={people} />
          </div>
        </CollapsibleContent>
      </Collapsible>
    </li>
  );
}
