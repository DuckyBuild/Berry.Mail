import type { MailTls } from "../services/mailTls";

export type Listener = {
  port: number;
  implicit_tls: boolean;
  local_host: string | null;
  hostname: string | null;
  mail_tls: MailTls | null;
};

export function clientEndpoint(row: Listener, t: (key: string) => string) {
  const host = row.hostname;
  const security = t(row.implicit_tls ? "clientTls" : "clientStarttls");
  const fields = [host ?? t("clientHostMissing"), String(row.port), security];
  const tls = row.mail_tls;
  if (tls?.state === "active") {
    if (!tls.hostname_matches) fields.push(t("mailTlsMismatch"));
    if (tls.validity.status !== "current") fields.push(t("tlsValidity_" + tls.validity.status));
  } else if (host) {
    fields.push(t("mailTlsTitle") + " · " + t("overviewUnknown"));
  }
  return fields.join(" · ");
}
