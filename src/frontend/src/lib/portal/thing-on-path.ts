import { decodePathValue } from "@/lib/portal/path-value";

export interface IdentitiesSubject {
  mode: "review" | "find";
  account?: string;
  person?: string;
  review?: string;
}

export function identitiesSubject(pathname: string): IdentitiesSubject {
  const account = /^\/manage\/identities\/accounts\/(.+)$/.exec(pathname);
  if (account?.[1]) {
    return { mode: "find", account: decodePathValue(account[1]) };
  }
  const person = /^\/manage\/identities\/people\/([^/]+)\/?$/.exec(pathname);
  if (person?.[1]) {
    return { mode: "find", person: decodePathValue(person[1]) };
  }
  const review = /^\/manage\/identities\/review\/(.+)$/.exec(pathname);
  if (review?.[1]) {
    return { mode: "review", review: decodePathValue(review[1]) };
  }
  if (pathname === "/manage/identities/find" || pathname.startsWith("/manage/identities/find/")) {
    return { mode: "find" };
  }
  return { mode: "review" };
}

export function repositoryFromPath(pathname: string): string | undefined {
  const match = /^\/explore\/[^/]+\/[^/]+\/(.+)$/.exec(pathname);
  return match?.[1] ? decodePathValue(match[1]) : undefined;
}

export function folderFromPath(pathname: string): string | undefined {
  const match = /^\/dashboards\/folders\/([^/]+)\/?$/.exec(pathname);
  return match?.[1] ? decodePathValue(match[1]) : undefined;
}
