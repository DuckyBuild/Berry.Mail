import { test } from "node:test";
import assert from "node:assert/strict";
import { verificationHelp } from "../src/domains/verification.ts";

test("DNS remedies follow the completed check and record type", () => {
  for (const [kind, remedy] of Object.entries({
    A: "Address", AAAA: "Address", MX: "Mx", TXT: "Dkim", PTR: "Ptr", forward: "Forward",
  })) {
    assert.equal(verificationHelp(kind, "invalid"), "dnsHelp" + remedy);
    assert.equal(verificationHelp(kind, "unreachable"), "dnsHelpResolver");
    const missing = ["PTR", "forward"].includes(kind) ? remedy : "Missing";
    assert.equal(verificationHelp(kind, "missing"), "dnsHelp" + missing);
    for (const state of [undefined, null, "pending", "verifying", "verified", "skipped"])
      assert.equal(verificationHelp(kind, state), undefined);
  }
});

test("specific DNS conflicts take precedence only on a failed comparison", () => {
  for (const [kind, conflict, key] of [
    ["MX", "mx_non_public_address", "dnsHelpMxNonPublic"],
    ["MX", "mx_target_address", "dnsHelpMxTargetAddress"],
    ["MX", "null_mx", "dnsHelpNullMx"],
    ["TXT", "multiple_txt", "dnsHelpMultipleTxt"],
    ["A", "cname", "dnsHelpCname"],
  ]) {
    assert.equal(verificationHelp(kind, "invalid", conflict), key);
    assert.equal(verificationHelp(kind, "verified", conflict), undefined);
    assert.equal(verificationHelp(kind, "unreachable", conflict), "dnsHelpResolver");
  }
});

test("additional address guidance is scoped to address record warnings", () => {
  for (const kind of ["A", "AAAA"])
    assert.equal(verificationHelp(kind, "warning", "additional_address"), "dnsHelpAdditionalAddress");
  assert.equal(verificationHelp("forward", "warning", "additional_address"), undefined);
});

test("MX routing warnings explain which hosts may receive mail", () => {
  assert.equal(verificationHelp("MX", "warning", "mx_mixed_addresses"), "dnsHelpMxMixedAddresses");
  assert.equal(verificationHelp("MX", "warning", "preferred_mx"), "dnsHelpPreferredMx");
  assert.equal(verificationHelp("MX", "warning", "shared_mx"), "dnsHelpSharedMx");
});

test("DNS polling backs off to a bounded fifteen-minute interval", async () => {
  const { verificationDelayMs } = await import("../src/domains/verification-delay.ts");
  assert.deepEqual([0, 1, 2, 3, 4, 5, 6, 1000].map(verificationDelayMs),
    [30000, 30000, 60000, 120000, 240000, 480000, 900000, 900000]);
});
