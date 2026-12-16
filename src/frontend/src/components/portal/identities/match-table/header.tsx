import { useTranslation } from "react-i18next";

import { TableHead, TableHeader, TableRow } from "@gears-frontx/ui-kit";

import { CELL } from "./layout";

export function MatchHeader({ check, inlineAction = false }: { check: React.ReactNode; inlineAction?: boolean }) {
  const { t } = useTranslation();
  return (
    <TableHeader role="rowgroup" className="grid md:sticky md:top-0 md:z-10 md:bg-background">
      <TableRow role="row" aria-rowindex={1} className="flex w-full">
        {check ? (
          <TableHead role="columnheader" className={CELL.check}>
            {check}
          </TableHead>
        ) : null}
        <TableHead role="columnheader" className={CELL.account}>
          {t("identities.table.account")}
        </TableHead>
        <TableHead
          role="columnheader"
          className={`${inlineAction ? CELL.personWithAction : CELL.person} @max-[41.5rem]:hidden`}
        >
          {t("identities.table.person")}
        </TableHead>
        {inlineAction ? null : (
          <TableHead role="columnheader" className={`${CELL.action} @max-[41.5rem]:hidden`}>
            <span className="sr-only">{t("identities.table.action")}</span>
          </TableHead>
        )}
        <TableHead role="columnheader" className={`${CELL.more} @max-[41.5rem]:hidden`}>
          <span className="sr-only">{t("identities.table.more_column")}</span>
        </TableHead>
      </TableRow>
    </TableHeader>
  );
}
