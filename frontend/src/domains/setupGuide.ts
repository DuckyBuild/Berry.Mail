import type { MailTls } from "../services/mailTls";

type Settings = {
  hostname: string;
  ipv4: string | null;
  ipv6: string | null;
  ipv6_confirmed: boolean;
};
export type RecordRow = {
  kind: string;
  fqdn: string;
  relative_name: string | null;
  value: string;
  priority: number | null;
};
export type CheckedRecord = {record: RecordRow; checked_at: number; status: string; conflict?: string};
export function recordResult(results: CheckedRecord[], record: RecordRow): CheckedRecord | undefined {
  return results.find(({record: saved}) => saved.kind === record.kind && saved.fqdn === record.fqdn
    && saved.value === record.value && saved.priority === record.priority);
}
type BoundListener = { port: number; loopback: boolean };
type ClientListener = BoundListener & { implicit_tls: boolean };
export type Plan = {
  active: boolean;
  inbound_smtp: BoundListener | null;
  client_listeners: { imap: ClientListener[]; submission: ClientListener[] };
  delivery_mode?: "direct_mx" | "relay";
  mail_tls?: MailTls | null;
  ttl_seconds: number;
  domain: string;
  settings: Settings | null;
  records: RecordRow[];
  forwarding_ownership?: { permitted: boolean; checked_at: number; recheck: { state: "unscheduled" | "due" | "checking" } | { state:"scheduled"; at:number } };
  ownership?: { record: RecordRow; verified_at: number | null };
  verification?: { checked_at: number; results: { status: string; conflict?: string }[] } | null;
};
export type PublishedMx = {state: "published"; records: [number, string][]} | {state: "missing" | "unreachable"};
export function publishedMxResult(mx: PublishedMx, t: (key: string) => string) {
  if (mx.state !== "published" || !mx.records.length) {
    return {records: [], note: t(mx.state === "unreachable" ? "dns_unreachable" : "dns_missing")};
  }
  const records = [...mx.records].sort(([left], [right]) => left - right);
  const [firstPriority, firstHost] = records[0];
  if (records.some(([, host]) => host === ".")) {
    return {records, note:t(records.length === 1 && firstPriority === 0 && firstHost === "." ? "dnsNoInboundMx" : "dnsInvalidNullMx")};
  } else {
    const hosts = new Set(records.filter(([priority]) => priority === firstPriority).map(([, host]) => host.toLowerCase()));
    return {records, note:t(hosts.size === 1 ? "dnsFirstMx" : "dnsEqualMx").replace("{hosts}", [...hosts].join(", "))};
  }
}

export type Policy = {
  owner: string;
  state: string;
  values: string[];
  suggestion: string | null;
};

export const guides = {
  Generic: "",
  Cloudflare: "https://developers.cloudflare.com/dns/troubleshooting/email-issues/",
  GoDaddy: "https://www.godaddy.com/help/add-an-mx-record-19234",
  Namecheap: "https://www.namecheap.com/support/knowledgebase/article.aspx/322/2237/how-can-i-set-up-mx-records-required-for-mail-service/",
  Route53: "https://docs.aws.amazon.com/Route53/latest/DeveloperGuide/resource-record-sets-creating.html",
  CloudDns: "https://docs.cloud.google.com/dns/docs/records",
  Porkbun: "https://kb.porkbun.com/article/68-how-to-edit-dns-records",
  Gabia: "https://customer.gabia.com/faq/detail/2929/2932",
};
export type Provider = keyof typeof guides;
export const policyKinds = ["spf", "dmarc"] as const;
type Policies = { spf: Policy | null; dmarc: Policy | null };

function route53Txt(value: string): string {
  const bytes = new TextEncoder().encode(value);
  const chunks: string[] = [];
  let chunk = "";
  for (const [index, byte] of bytes.entries()) {
    if (index && index % 255 === 0) {
      chunks.push(chunk);
      chunk = "";
    }
    if (byte === 34 || byte === 92) chunk += "\\" + String.fromCharCode(byte);
    else if (byte < 32 || byte > 126) chunk += "\\" + byte.toString(8).padStart(3, "0");
    else chunk += String.fromCharCode(byte);
  }
  chunks.push(chunk);
  return chunks.map(part => '"' + part + '"').join(" ");
}

export function providerRecord(record: RecordRow, provider: Provider): RecordRow {
  const row = { ...record };
  if ((provider === "Route53" || provider === "Porkbun") && row.relative_name === "@") row.relative_name = "";
  if (provider === "Route53") {
    if (row.kind === "TXT") row.value = route53Txt(row.value);
    if (row.kind === "MX" && row.priority !== null) {
      row.value = row.priority + " " + row.value;
      row.priority = null;
    }
  }
  return row;
}

export function policyRecord(plan: Plan, kind: "spf" | "dmarc", policy: Policy | null): RecordRow | null {
  if (policy?.state !== "missing" || !policy.suggestion || (kind === "spf" && plan.delivery_mode === "relay")) return null;
  const relative = kind === "spf" ? "@" : "_dmarc";
  const owner = (kind === "spf" ? "" : "_dmarc.") + plan.domain + ".";
  if (policy.owner !== owner) return null;
  return {kind: "TXT", fqdn: owner, relative_name: relative, value: policy.suggestion, priority: null};
}

export function wizardPolicyRows(plan: Plan, policies: Policies): (RecordRow & {status: string})[] {
  return policyKinds.flatMap(kind => {
    const policy = policies[kind];
    const suggestion = policyRecord(plan, kind, policy);
    if (suggestion) return [{...suggestion, status: "missing"}];
    const owner = (kind === "spf" ? "" : "_dmarc.") + plan.domain + ".";
    if (policy?.state !== "published" || policy.owner !== owner || policy.values.length !== 1) return [];
    return [{kind: "TXT", fqdn: owner, relative_name: kind === "spf" ? "@" : "_dmarc",
      value: policy.values[0], priority: null, status: "published"}];
  });
}

export function copyRecords(plan: Plan, provider: Provider, policies: Policies): string {
  const rows = [...plan.records];
  if (plan.ownership) rows.push(plan.ownership.record);
  for (const kind of policyKinds) {
    const row = policyRecord(plan, kind, policies[kind]);
    if (row) rows.push(row);
  }
  return rows.map(row => providerRecord(row, provider))
    .map(row => [row.kind, row.fqdn, row.priority ?? "", row.value].join("\t")).join("\n");
}

export function inboundGuidance(listener: Plan["inbound_smtp"], t: (key: string) => string): string[] {
  const lines = [listener
    ? t("inboundPort").replace("{port}", String(listener.port)) + (listener.loopback ? " · " + t("clientLoopback") : "")
    : t("clientDisabled")];
  if (listener && listener.port !== 25) lines.push(t("inboundMxPort").replace("{port}", String(listener.port)));
  lines.push(t("inboundUnverified"));
  return lines;
}

export function setupGuide(
  plan: Plan,
  provider: Provider,
  policies: Policies,
  t: (key: string) => string,
  mx: PublishedMx | null = null,
  verification?: {results: CheckedRecord[]; locale: string},
): string {
  if (!plan.settings) return "";
  const lines = [
    t("dnsTitle") + " — " + plan.domain,
    t("dnsHost") + " · " + plan.settings.hostname,
    ...(plan.active === false ? [t("domainAccountsDisabled")] : []),
    "",
    t("dnsInstructions"),
    t("dnsProvider" + provider),
    t("dnsGuide" + provider),
  ];
  if (guides[provider]) lines.push(guides[provider]);
  lines.push("", t("inboundListener"), ...inboundGuidance(plan.inbound_smtp, t));
  const records = plan.ownership ? [...plan.records, plan.ownership.record] : plan.records;
  for (const raw of records) {
    const record = providerRecord(raw, provider);
    lines.push("", record.kind, t(raw === plan.ownership?.record ? "dnsOwnershipHelp" : "dnsPurpose" + record.kind), t("dnsFullName") + " · " + record.fqdn);
    lines.push(record.relative_name === null
      ? t("dnsExternal")
      : t("dnsRelative") + " · " + (record.relative_name || t("dnsLeaveEmpty")));
    lines.push(t("dnsValue") + " · " + record.value);
    lines.push(t("dnsTtlSeconds") + " · " + plan.ttl_seconds);
    if (record.priority !== null) lines.push(t("dnsPriority") + " · " + record.priority);
    if (raw !== plan.ownership?.record) {
      const result = recordResult(verification?.results ?? [], raw);
      lines.push(t("dns_" + (result?.status ?? "pending")));
      if (result) {
        const when = new Date(result.checked_at * 1000).toLocaleString(verification?.locale);
        lines.push(t("dnsLastChecked") + " · " + when);
      }
    }
  }
  for (const kind of policyKinds) {
    const policy = policies[kind];
    lines.push("", t(kind + "Title"), policy ? t(kind + "_" + policy.state) : t("dns_pending"));
    if (kind === "spf" && plan.delivery_mode === "relay") lines.push(t("spfRelay"));
    if (policy) {
      lines.push(t("dnsFullName") + " · " + policy.owner);
      const version = kind === "spf" ? /^v=spf1(?: |$)/i : /^v\s*=\s*DMARC1(?:\s*;|$)/;
      for (const value of policy.values) {
        if (version.test(value) && /^[ -~]+$/.test(value)) lines.push(t("dnsObservedTxt") + " · " + value);
      }
    }
    const row = policyRecord(plan, kind, policy);
    if (row) {
      const record = providerRecord(row, provider);
      lines.push("TXT", t("dnsValue") + " · " + record.value,
        t("dnsRelative") + " · " + (record.relative_name || t("dnsLeaveEmpty")),
        t("dnsTtlSeconds") + " · " + plan.ttl_seconds);
    }
  }
  if (mx) {
    lines.push("", t("dnsPublishedMx"));
    const {records, note} = publishedMxResult(mx, t);
    lines.push(...records.map(([priority, host]) => t("dnsPriority") + " " + priority + " · " + host), note);
  }
  const addresses = plan.records.filter(r => r.kind === "A" || r.kind === "AAAA");
  if (addresses.length) {
    lines.push("", t("dnsReverse"), t("dnsReverseHelp"));
    for (const record of addresses) lines.push(record.value + " → " + plan.settings.hostname);
  }
  return lines.join("\n") + "\n";
}
