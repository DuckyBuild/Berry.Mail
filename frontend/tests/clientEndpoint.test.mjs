import test from "node:test";
import assert from "node:assert/strict";
import { clientEndpoint } from "../src/mailbox/clientEndpoint.ts";

test("mail client settings include certificate warnings in the displayed and copied endpoint", () => {
  const row = { hostname: "mail.example.org", port: 587, implicit_tls: false };
  const t = key => key;
  assert.equal(clientEndpoint({ ...row, mail_tls: {
    state: "active", hostname_matches: false, validity: { status: "expired" },
  } }, t), "mail.example.org · 587 · clientStarttls · mailTlsMismatch · tlsValidity_expired");
  assert.equal(clientEndpoint({ ...row, mail_tls: {
    state: "active", hostname_matches: true, validity: { status: "current" },
  } }, t), "mail.example.org · 587 · clientStarttls");
  assert.equal(clientEndpoint({ ...row, hostname: null, mail_tls: null }, t),
    "clientHostMissing · 587 · clientStarttls");
});
