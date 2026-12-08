// Only offer a remedy when a completed lookup supports it.
export function verificationHelp(kind: string, status?: string | null, conflict?: string): string | undefined {
  if (status === "unreachable") return "dnsHelpResolver";
  if (status === "missing") {
    if (kind === "PTR") return "dnsHelpPtr";
    if (kind === "forward") return "dnsHelpForward";
    return "dnsHelpMissing";
  }
  if ((kind === "A" || kind === "AAAA") && status === "warning" && conflict === "additional_address")
    return "dnsHelpAdditionalAddress";
  if (kind === "MX" && status === "warning") {
    if (conflict === "preferred_mx") return "dnsHelpPreferredMx";
    if (conflict === "mx_mixed_addresses") return "dnsHelpMxMixedAddresses";
    if (conflict === "shared_mx") return "dnsHelpSharedMx";
  }
  if (status !== "invalid") return;
  switch (conflict) {
    case "multiple_txt": return "dnsHelpMultipleTxt";
    case "mx_non_public_address": return "dnsHelpMxNonPublic";
    case "mx_target_address": return "dnsHelpMxTargetAddress";
    case "null_mx": return "dnsHelpNullMx";
    case "cname": return "dnsHelpCname";
  }
  switch (kind) {
    case "A":
    case "AAAA": return "dnsHelpAddress";
    case "MX": return "dnsHelpMx";
    case "TXT": return "dnsHelpDkim";
    case "PTR": return "dnsHelpPtr";
    case "forward": return "dnsHelpForward";
  }
}
