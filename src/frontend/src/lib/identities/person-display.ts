import type { TFunction } from "i18next";

import { LOCALE } from "@/config/constants";
import { normalizePersonId } from "@/lib/metrics/entity";

const NAME_LIST = new Intl.ListFormat(LOCALE, { type: "conjunction" });

export interface PersonNaming {
  display_name?: string | null;
  username?: string | null;
  email?: string | null;
}

export function personName(person: PersonNaming): string | null {
  return (
    person.display_name?.trim() ||
    person.username?.trim() ||
    person.email?.trim() ||
    null
  );
}

export function personDetail(person: PersonNaming & { job_title?: string | null }): string {
  const name = personName(person);
  return [person.job_title, person.email]
    .map((value) => value?.trim())
    .filter((value): value is string => Boolean(value) && value !== name)
    .join(" · ");
}

type NamedPerson = PersonNaming & { person_id: string; job_title?: string | null };

export function distinctName(person: NamedPerson, among: readonly NamedPerson[], t: TFunction): string | null {
  const name = personName(person);
  const title = person.job_title?.trim();
  if (!name || !title) return name;
  const id = normalizePersonId(person.person_id);
  const namesake = among.some((other) => normalizePersonId(other.person_id) !== id && personName(other) === name);
  return namesake ? t("identities.merge.named", { name, detail: title }) : name;
}

export function personNames(
  people: readonly NamedPerson[],
  t: TFunction,
  among: readonly NamedPerson[] = [],
): string {
  const named = people.map((person) => distinctName(person, among, t)).filter((name) => name !== null);
  const unnamed = people.length - named.length;
  if (unnamed === 0) return NAME_LIST.format(named);
  return NAME_LIST.format([...named, t("identities.person.unnamed_people", { count: unnamed })]);
}

export function personDisplayName(
  person: PersonNaming & { person_id: string },
): string {
  return personName(person) ?? person.person_id;
}
