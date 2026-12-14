import { useState } from "react";
import { useTranslation } from "react-i18next";
import { KeyRound, MoreHorizontal, Plus } from "lucide-react";
import {
  Badge,
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@gears-frontx/ui-kit";

import type { ApiTokenEntry } from "@/api/api-tokens-client";
import { ApiTokenCreateDialog } from "@/components/portal/api-token-create-dialog";
import { ApiTokenRevokeDialog } from "@/components/portal/api-token-revoke-dialog";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { formatUtcClock } from "@/lib/format";
import { tokenStanding } from "@/lib/portal/api-token-lifetime";
import { inCatalogueOrder } from "@/lib/portal/api-token-scopes";
import { TEXT_NAME } from "@/lib/type-scale";
import { useApiTokens } from "@/queries/api-tokens";

const DATE_PATTERN = "d MMM yyyy";

export function ApiTokensView() {
  const { t } = useTranslation();
  const [creating, setCreating] = useState(false);

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-4 p-6">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="flex max-w-2xl flex-col gap-1">
          <h2 className={TEXT_NAME}>{t("api_tokens.title")}</h2>
          <p className="text-sm text-muted-foreground">
            {t("api_tokens.subtitle")}
          </p>
        </div>
        <Button icon={<Plus />} onClick={() => setCreating(true)}>
          {t("api_tokens.create_token")}
        </Button>
      </div>
      <TokenList />
      {creating ? (
        <ApiTokenCreateDialog onClose={() => setCreating(false)} />
      ) : null}
    </div>
  );
}

function TokenList() {
  const { t } = useTranslation();
  const tokens = useApiTokens();
  const [revoking, setRevoking] = useState<ApiTokenEntry | null>(null);
  const [now] = useState(() => new Date());

  if (tokens.isPending) return <CenteredSpinner />;
  if (tokens.isError) {
    return (
      <ComingSoon
        variant="row"
        state="error"
        label={t("api_tokens.list.load_failed")}
      />
    );
  }

  const entries = tokens.data.pages.flatMap((page) => page.items);
  if (entries.length === 0) return <NoTokens />;

  return (
    <>
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>{t("api_tokens.list.name")}</TableHead>
            <TableHead>{t("api_tokens.list.token")}</TableHead>
            <TableHead>{t("api_tokens.list.access")}</TableHead>
            <TableHead>{t("api_tokens.list.status")}</TableHead>
            <TableHead>{t("api_tokens.list.expires")}</TableHead>
            <TableHead>
              <span className="sr-only">{t("api_tokens.list.actions")}</span>
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {entries.map((entry) => (
            <TokenRow
              key={entry.token_id}
              entry={entry}
              now={now}
              onRevoke={() => setRevoking(entry)}
            />
          ))}
        </TableBody>
      </Table>
      {tokens.hasNextPage ? (
        <Button
          variant="outline"
          className="self-center"
          disabled={tokens.isFetchingNextPage}
          onClick={() => void tokens.fetchNextPage()}
        >
          {t("api_tokens.list.load_more")}
        </Button>
      ) : null}
      {revoking ? (
        <ApiTokenRevokeDialog
          entry={revoking}
          onClose={() => setRevoking(null)}
        />
      ) : null}
    </>
  );
}

function NoTokens() {
  const { t } = useTranslation();

  return (
    <Empty className="rounded-lg border border-dashed border-border py-10">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <KeyRound />
        </EmptyMedia>
        <EmptyTitle>{t("api_tokens.list.empty_title")}</EmptyTitle>
        <EmptyDescription>
          {t("api_tokens.list.empty_description")}
        </EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}

function TokenRow({
  entry,
  now,
  onRevoke,
}: {
  entry: ApiTokenEntry;
  now: Date;
  onRevoke: () => void;
}) {
  const { t } = useTranslation();

  return (
    <TableRow>
      <TableCell>
        <span className="flex flex-col">
          <span className="font-medium">{entry.label}</span>
          <span className="text-xs text-muted-foreground">
            {t("api_tokens.list.created_on", {
              date: formatUtcClock(entry.created_at, DATE_PATTERN),
            })}
          </span>
        </span>
      </TableCell>
      <TableCell>
        <code className="font-mono text-xs">{entry.hint}</code>
      </TableCell>
      <TableCell>
        <ScopeBadges scopes={entry.scopes} />
      </TableCell>
      <TableCell>
        <StatusBadge entry={entry} now={now} />
      </TableCell>
      <TableCell className="whitespace-nowrap">
        {formatUtcClock(entry.expires_at, DATE_PATTERN)}
      </TableCell>
      <TableCell className="text-right">
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                variant="ghost"
                size="sm"
                icon={<MoreHorizontal />}
                aria-label={t("api_tokens.list.actions_named", {
                  label: entry.label,
                })}
              />
            }
          />
          <DropdownMenuContent align="end">
            <DropdownMenuGroup>
              <DropdownMenuItem variant="destructive" onClick={onRevoke}>
                {t("api_tokens.list.revoke")}
              </DropdownMenuItem>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      </TableCell>
    </TableRow>
  );
}

function ScopeBadges({ scopes }: { scopes: string[] }) {
  return (
    <div className="flex flex-wrap gap-1">
      {inCatalogueOrder(scopes).map((scope) => (
        <Badge key={scope} variant="secondary" className="font-mono">
          {scope}
        </Badge>
      ))}
    </div>
  );
}

function StatusBadge({ entry, now }: { entry: ApiTokenEntry; now: Date }) {
  const { t } = useTranslation();
  const standing = tokenStanding(entry, now);

  switch (standing.kind) {
    case "active":
      return (
        <Badge variant="success" dot>
          {t("api_tokens.status.active")}
        </Badge>
      );
    case "expiring":
      return (
        <Badge variant="warning" dot>
          {t("api_tokens.status.expiring", { count: standing.days })}
        </Badge>
      );
    case "expired":
      return (
        <Badge variant="secondary">{t("api_tokens.status.expired")}</Badge>
      );
  }
}
