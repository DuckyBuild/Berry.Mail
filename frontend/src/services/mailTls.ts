export type MailTls = { state: "inactive" | "unavailable" } | {
  state: "active";
  hostname_matches: boolean;
  validity: { status: string; expires_at: number };
};
