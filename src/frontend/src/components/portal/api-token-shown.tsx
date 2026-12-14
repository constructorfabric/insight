import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Button,
  CodeBlock,
  CodeBlockActions,
  CodeBlockContent,
  CodeBlockCopyButton,
  CodeBlockHeader,
  CodeBlockTitle,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@gears-frontx/ui-kit";

import type { CreatedApiToken } from "@/api/api-tokens-client";
import { formatUtcClock } from "@/lib/format";

type Example = { titleKey: string; code: string };

const COPIED_SIGN_MS = 2000;

function sqlExample(origin: string, token: string): string {
  return [
    `curl ${origin}/api/sql/query \\`,
    `  -H "Authorization: Bearer ${token}" \\`,
    '  -H "Content-Type: application/json" \\',
    `  -d '{"sql": "SELECT 1 AS answer"}'`,
  ].join("\n");
}

function v3Example(origin: string, token: string): string {
  return [
    `curl ${origin}/api/v3/v1/dashboards \\`,
    `  -H "Authorization: Bearer ${token}"`,
  ].join("\n");
}

function mcpExample(origin: string, token: string): string {
  return JSON.stringify(
    {
      mcpServers: {
        insight: {
          type: "http",
          url: `${origin}/mcp/v3`,
          headers: { Authorization: `Bearer ${token}` },
        },
      },
    },
    null,
    2
  );
}

function examplesFor(
  scopes: string[],
  origin: string,
  token: string
): Example[] {
  const held = new Set(scopes);
  const examples: Example[] = [];
  if (held.has("v3:api")) {
    examples.push({
      titleKey: "api_tokens.shown.try_v3",
      code: v3Example(origin, token),
    });
  }
  if (held.has("v3:mcp")) {
    examples.push({
      titleKey: "api_tokens.shown.try_mcp",
      code: mcpExample(origin, token),
    });
  }
  if (held.has("sql:read")) {
    examples.push({
      titleKey: "api_tokens.shown.try_sql",
      code: sqlExample(origin, token),
    });
  }
  return examples;
}

async function copied(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function ApiTokenShown({
  created,
  onDone,
}: {
  created: CreatedApiToken;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  const [copyFailed, setCopyFailed] = useState(false);
  const [tokenCopied, setTokenCopied] = useState(false);
  const examples = examplesFor(
    created.scopes,
    window.location.origin,
    created.token
  );

  useEffect(() => {
    if (!tokenCopied) {
      return undefined;
    }
    const timer = window.setTimeout(
      () => setTokenCopied(false),
      COPIED_SIGN_MS
    );
    return () => window.clearTimeout(timer);
  }, [tokenCopied]);

  const copyToken = async () => {
    const ok = await copied(created.token);
    setCopyFailed(!ok);
    setTokenCopied(ok);
  };

  const copyAndClose = async () => {
    if (await copied(created.token)) {
      onDone();
      return;
    }
    setCopyFailed(true);
  };

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("api_tokens.shown.title")}</DialogTitle>
        <DialogDescription>
          {t("api_tokens.shown.description", {
            label: created.label,
            date: formatUtcClock(created.expires_at, "d MMM yyyy"),
          })}
        </DialogDescription>
      </DialogHeader>
      <div className="flex flex-col gap-3 text-sm">
        <Alert className="border-warning">
          <AlertTitle>{t("api_tokens.shown.once_title")}</AlertTitle>
          <AlertDescription>{t("api_tokens.shown.once_body")}</AlertDescription>
        </Alert>
        <InputGroup>
          <InputGroupInput
            readOnly
            aria-label={t("api_tokens.shown.token")}
            value={created.token}
            className="font-mono text-xs"
            onFocus={(event) => event.target.select()}
          />
          <InputGroupAddon align="inline-end">
            <InputGroupButton
              variant="ghost"
              aria-label={t(
                tokenCopied
                  ? "api_tokens.shown.token_copied"
                  : "api_tokens.shown.copy_token"
              )}
              icon={tokenCopied ? <Check /> : <Copy />}
              onClick={() => void copyToken()}
            />
          </InputGroupAddon>
        </InputGroup>
        {copyFailed ? (
          <span role="alert" className="text-xs text-destructive">
            {t("api_tokens.shown.copy_failed")}
          </span>
        ) : null}
        {examples.map((example) => (
          <CodeBlock key={example.titleKey} size="sm">
            <CodeBlockHeader>
              <CodeBlockTitle>{t(example.titleKey)}</CodeBlockTitle>
              <CodeBlockActions>
                <CodeBlockCopyButton value={example.code} />
              </CodeBlockActions>
            </CodeBlockHeader>
            <CodeBlockContent wrap>{example.code}</CodeBlockContent>
          </CodeBlock>
        ))}
      </div>
      <DialogFooter>
        <Button variant="outline" onClick={onDone}>
          {t("api_tokens.shown.done")}
        </Button>
        <Button onClick={() => void copyAndClose()}>
          {t("api_tokens.shown.copy_and_close")}
        </Button>
      </DialogFooter>
    </>
  );
}
