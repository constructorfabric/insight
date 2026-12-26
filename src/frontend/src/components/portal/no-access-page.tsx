import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import { linkTo } from "@/lib/portal/portal-routes";
import { TEXT_BODY, TEXT_TITLE } from "@/lib/type-scale";

export function NoAccessPage() {
  const { t } = useTranslation();

  return (
    <div className="mx-auto flex w-full max-w-md flex-col gap-3 p-8">
      <h1 className={TEXT_TITLE}>{t("portal.no_access")}</h1>
      <p className={TEXT_BODY}>{t("portal.no_access_help")}</p>
      <Link {...linkTo({ zone: "overview" })} search className="text-sm font-medium underline">
        {t("nav.home")}
      </Link>
    </div>
  );
}
