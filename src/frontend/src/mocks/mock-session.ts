import { PEOPLE } from "./registry";

const defaultPerson = PEOPLE[0];

export const MOCK_SESSION = {
  user: defaultPerson?.person_id ?? "00000000-0000-0000-0000-0000000000bb",
  email: defaultPerson?.email ?? "carol.chen@example.com",
  tenant_id: "00000000-0000-0000-0000-000000000001",
  roles: ["user"],
  csrf_token: "mock-csrf-token",
};
