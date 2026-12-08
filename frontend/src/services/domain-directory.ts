import { api, ApiError, type Page } from "./api";

export type Account = { id: number; address: string; active: boolean; can_reset_password: boolean };
export type Domain = { id: number; name: string; active: boolean };
export type DomainSummary = Domain & {
  account_count: number;
  membership: string;
  mail_hostname: string | null;
  ownership_verified_at: number | null;
  used: number;
  sent_today: number;
};
export type { Page } from "./api";
export type Alias = {
  local: string;
  address: string;
  target: string;
  account: number;
};

export function readAccounts(
  domain: number,
  after: number | null = null,
  limit?: number,
) {
  const query = new URLSearchParams();
  if (after !== null) query.set("after", String(after));
  if (limit !== undefined) query.set("limit", String(limit));
  return api<Page<Account>>(
    "domains/" + domain + "/accounts" + (query.size ? "?" + query : ""),
  );
}
export function readAliases(domain: number, after: string | null = null) {
  return api<Page<Alias, string>>(
    "domains/" +
      domain +
      "/aliases" +
      (after === null ? "" : "?after=" + encodeURIComponent(after)),
  );
}
export async function readAliasDirectory(domain: number) {
  const [aliases, accounts, target] = await Promise.all([
    readAliases(domain),
    readAccounts(domain),
    api<{ account: number | null }>("domains/" + domain + "/catch-all"),
  ]);
  let catchAll = accounts.items.find((a) => a.id === target.account) ?? null;
  if (target.account !== null && !catchAll) {
    const page = await readAccounts(domain, target.account - 1, 1);
    catchAll = page.items.find((a) => a.id === target.account) ?? null;
    if (!catchAll) throw new ApiError("catchChanged", 409);
  }
  return { aliases, accounts, catchAll };
}
