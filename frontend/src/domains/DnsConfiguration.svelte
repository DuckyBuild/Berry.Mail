<script module lang="ts">
  import type { Plan, Policy, PublishedMx, RecordRow, CheckedRecord } from "./setupGuide";
  type ReverseCheck = {
    hostname: string;
    address: string;
    ptr: string;
    forward_confirmation: string | null;
  };

</script>

<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import {spfConfirmations,isConfirmed,confirmSenders} from "./spfConfirmation";
  import { recordResult, copyRecords, inboundGuidance, publishedMxGuidance, policyKinds, policyRecord, providerRecord, setupGuide, type Provider } from "./setupGuide";
  import { verificationDelayMs } from "./verification-delay";
  import { verificationHelp } from "./verification";
  import { copyText } from "../services/clipboard";
  import { untrack } from "svelte";
  import { api, ApiError } from "../services/api";
  import Button from "../design/DesignButton.svelte";
  import DnsProviderGuide from "./DnsProviderGuide.svelte";
  import Field from "../design/DesignTextField.svelte";
  let {
    initial,
    updated,
    serverAdmin,
    domainId,
    lang,
    t,
    act,
    busy,
    back,
  }: {
    initial: Plan;
    updated?: (plan: Plan)=>void;
    serverAdmin: boolean;
    domainId: number;
    lang: string;
    t: (key: string) => string;
    act: (fn: () => Promise<void>) => Promise<void>;
    busy: boolean;
    back?: () => void;
  } = $props();
  let plan = $state(untrack(() => initial));
  let hostname = $state(untrack(() => plan.settings?.hostname ?? ""));
  let ipv4 = $state(untrack(() => plan.settings?.ipv4 ?? ""));
  let ipv6 = $state(untrack(() => plan.settings?.ipv6 ?? ""));
  let confirmedFor = $state(
    untrack(() => (plan.settings?.ipv6_confirmed ? plan.settings.ipv6 : null)),
  );
  const clientServices = ["imap", "submission"] as const;
  const families = ["ipv4", "ipv6"] as const;
  type ObservedAddresses = { ipv4: string | null; ipv6: string | null };
  let observed = $state<ObservedAddresses | null>(null);
  async function detectAddresses() {
    observed = null;
    observed = await api<ObservedAddresses>("system/public-addresses", "POST");
  }
  let provider = $state<Provider>("Generic");
  function previousChecks(current: Plan): CheckedRecord[] {
    const snapshot = current.verification;
    if (!snapshot || snapshot.results.length !== current.records.length) return [];
    return current.records.map((record, i) => ({
      record, checked_at: snapshot.checked_at, ...snapshot.results[i],
    }));
  }
  let checked = $state<CheckedRecord[]>(untrack(() => previousChecks(plan)));
  let relayPassed = $state(false);
  async function testRelay() {
    relayPassed = false;
    await api("domains/" + domainId + "/relay-test", "POST");
    relayPassed = true;
  }
  let notice = $state("");
  let ownership = $derived(plan.ownership);
  let ownershipStatus = $state("");
  async function refreshOwnership() {
    const current = await api<Plan>(endpoint);
    plan.forwarding_ownership = current.forwarding_ownership;
    plan.ownership = current.ownership;
    ownershipStatus = "";
  }
  async function checkOwnership() {
    const check = await api<{status: string; verified_at: number | null}>(endpoint + "/ownership/verify", "POST");
    if (ownership) ownership.verified_at = check.verified_at;
    if (plan.forwarding_ownership) await refreshOwnership();
    ownershipStatus = check.status;
    updated?.(plan);
  }
  let spf = $state<Policy | null>(null);
  const directOnly = $derived(isConfirmed($spfConfirmations,domainId,plan));
  let policy = $state<Policy | null>(null);
  let mx = $state<PublishedMx | null>(null);
  async function inspectMx() {
    mx = null;
    mx = await api<PublishedMx>(endpoint + "/mx", "POST");
  }
  let reverseChecks = $state<ReverseCheck[]>([]);
  let checkingReverse = $state(false);
  let addresses = $derived(
    plan.records
      .filter((record) => record.kind === "A" || record.kind === "AAAA")
      .map((record) => record.value),
  );
  let verifying = $state(false);
  let automatic = $state(false);
  let attempts = $state(0);
  let visible = $state(!document.hidden);
  $effect(() => {
    if (!automatic || !visible || busy || verifying) return;
    const timer = window.setTimeout(() => {
      if (!document.hidden) void act(verify);
    }, verificationDelayMs(attempts));
    return () => window.clearTimeout(timer);
  });
  const endpoint = $derived("domains/" + domainId + "/dns");
  function resultFor(record: RecordRow) {
    return recordResult(checked, record);
  }
  async function save() {
    notice = "";
    plan = await api<Plan>(endpoint, "PUT", {
      hostname: hostname.trim(),
      ipv4: ipv4.trim() || null,
      ipv6: ipv6.trim() || null,
      ipv6_confirmed: !!ipv6.trim() && confirmedFor === ipv6.trim(),
    });
    hostname = plan.settings!.hostname;
    ipv4 = plan.settings!.ipv4 ?? "";
    ipv6 = plan.settings!.ipv6 ?? "";
    confirmedFor = plan.settings!.ipv6_confirmed ? ipv6 : null;
    checked = previousChecks(plan);
    attempts = 0;
    reverseChecks = [];
    if (spf?.state !== "published" && spf?.state !== "duplicate" && spf?.state !== "review") spf = null;
    if(!isConfirmed($spfConfirmations,domainId,plan))confirmSenders(domainId,plan,false);
    notice = "dnsSaved";
    updated?.(plan);
  }
  async function verify() {
    verifying = true;
    notice = "";
    try {
      checked = await api<CheckedRecord[]>(endpoint + "/verify", "POST");
      if (plan.records.length && plan.records.every(record => resultFor(record)?.status === "verified")) {
        automatic = false;
      }
    } catch (error) {
      if (error instanceof ApiError && [401, 403, 404].includes(error.status)) automatic = false;
      throw error;
    } finally {
      if (automatic) attempts++;
      verifying = false;
    }
  }
  async function inspectPolicy(kind: string) {
    if (kind === "spf") {
      spf = null;
      notice = "";
      spf = await api<Policy>(endpoint + "/spf", "POST", {
        direct_senders: directOnly ? addresses : [],
      });
      return;
    }
    policy = null;
    notice = "";
    policy = await api<Policy>(endpoint + "/dmarc", "POST");
  }
  const exportPolicies = $derived({
    spf: policyRecord(plan, "spf", spf)?.value ?? null,
    dmarc: policyRecord(plan, "dmarc", policy)?.value ?? null,
  });
  async function exportCheckedZone() {
    const zone = await api<string>(endpoint + "/zone", "POST", exportPolicies);
    const link = document.createElement("a");
    link.href = "data:text/dns;charset=utf-8," + encodeURIComponent(zone);
    link.download = "mail.zone";
    link.click();
  }
  async function verifyReverse() {
    checkingReverse = true;
    reverseChecks = [];
    notice = "";
    try {
      reverseChecks = await api<ReverseCheck[]>(endpoint + "/reverse", "POST");
    } finally {
      checkingReverse = false;
    }
  }
  async function copy(value: string) {
    notice = await copyText(value);
  }
</script>

<svelte:document onvisibilitychange={() => (visible = !document.hidden)} />

<div class="stack">
  <PageTitle icon="dns" title={t("dnsTitle")}/>
  <strong>{plan.domain}</strong>
  {#if !plan.active}<p>{t("domainAccountsDisabled")}</p>{/if}
  <section class="record" aria-label={t("inboundListener")}>
    <h2>{t("inboundListener")}</h2>
    {#each inboundGuidance(plan.inbound_smtp, t) as line}
      <p>{line}</p>
    {/each}
    <Button variant="secondary" disabled={busy} onclick={() => act(inspectMx)}>{t("dnsInspectMx")}</Button>
    {#if mx}
      <div role="status">
        {#each publishedMxGuidance(mx, t) as line}
          <p>{line}</p>
        {/each}
      </div>
    {/if}
  </section>
  {#each clientServices as service}
    <section class="record" aria-label={t(service)}>
      <h2>{t(service)}</h2>
      {#each plan.client_listeners[service] as listener}
        <p>{[
          t("inboundPort").replace("{port}", String(listener.port)),
          t(listener.implicit_tls ? "clientTls" : "clientStarttls"),
          ...(listener.loopback ? [t("clientLoopback")] : []),
        ].join(" · ")}</p>
      {:else}
        <p>{t("clientDisabled")}</p>
      {/each}
    </section>
  {/each}
  {#if serverAdmin && plan.delivery_mode === "relay"}
    <div class="actions"><Button variant="secondary" disabled={busy} onclick={() => act(testRelay)}>{t("testRelay")}</Button></div>
    {#if relayPassed}<p role="status">{t("relayTestPassed")}</p>{/if}
  {/if}
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void act(save);
    }}
  >
    <Field label={t("dnsHost")} bind:value={hostname} disabled={busy} />
    <Field
      label={t("dnsV4")}
      bind:value={ipv4}
      required={false}
      disabled={busy}
    />
    <Field
      label={t("dnsV6")}
      bind:value={ipv6}
      required={false}
      disabled={busy}
    />
    {#if serverAdmin}
      <p>{t("dnsDetectHelp")}</p>
      <Button variant="secondary" disabled={busy} onclick={() => act(detectAddresses)}>{t("dnsDetectAddresses")}</Button>
      {#if observed}
        <div class="stack" role="status">
          {#each families as family}
            {@const address = observed[family]}
            {#if address}
              <Button variant="plain" disabled={busy} onclick={() => {
                if (family === "ipv4") ipv4 = address;
                else { ipv6 = address; confirmedFor = null; }
              }}>{t("dnsUseIp").replace("{address}", address)}</Button>
            {:else}
              <p>{t("dnsFamilyUnavailable").replace("{family}", family === "ipv4" ? "IPv4" : "IPv6")}</p>
            {/if}
          {/each}
        </div>
      {/if}
    {/if}
    {#if ipv6.trim()}<label
        ><input
          type="checkbox"
          checked={confirmedFor === ipv6.trim()}
          onchange={(e) =>
            (confirmedFor = e.currentTarget.checked ? ipv6.trim() : null)}
          disabled={busy}
        />
        {t("dnsConfirmV6")}</label
      >{/if}
    <div class="actions">
      <Button type="submit" disabled={busy}>{t("dnsGenerate")}</Button>
      {#if back}<Button variant="secondary" disabled={busy} onclick={back}
        >{t("back")}</Button
      >{/if}
    </div>
    {#if notice === "dnsSaved"}<p role="status">{t(notice)}</p>{/if}
  </form>
  {#each policyKinds as kind}
    {@const inspection = kind === "spf" ? spf : policy}
    {@const proposed = policyRecord(plan, kind, inspection)}
    <section class="record" aria-label={t(kind + "Title")}>
      <h2>{t(kind + "Title")}</h2>
      {#if kind === "spf" && plan.delivery_mode === "relay"}
        <p>{t("spfRelay")}</p>
      {:else if kind === "spf" && addresses.length}
        <label
          ><input
            type="checkbox"
            checked={directOnly}
            disabled={busy}
            onchange={(e) => {
              confirmSenders(domainId,plan,e.currentTarget.checked);
              spf = null;
            }}
          />
          {t("spfDirect")} <code>{addresses.join(", ")}</code></label
        >
      {/if}
      <Button
        variant="secondary"
        disabled={busy}
        onclick={() => act(() => inspectPolicy(kind))}
        >{t(kind + "Check")}</Button
      >
      {#if inspection}
        <div role="status">{t(kind + "_" + inspection.state)}</div>
        {#each inspection.values.length ? inspection.values : [null] as value}
          <div class="policy-result">
            <span class="record-type">TXT</span>
            <code>{inspection.owner}</code>
            {#if value !== null}<code class="policy-value">{value}</code>{/if}
          </div>
        {/each}
        {#if proposed}
          {@const entry = providerRecord(proposed, provider)}
          <div class="policy-result">
            <span>{t("dnsRelative")} <code>{entry.relative_name || t("dnsLeaveEmpty")}</code></span>
            <span>{t("dnsValue")} <code>{entry.value}</code></span>
            <span>{t("dnsTtlSeconds")} <code>{plan.ttl_seconds}</code></span>
          </div>
          <div class="actions">
            <Button variant="plain" onclick={() => copy(entry.fqdn)}
              >{t("dnsCopyFull")}</Button
            >
            {#if entry.relative_name}<Button variant="plain" onclick={() => copy(entry.relative_name!)}>{t("dnsCopyRelative")}</Button>{/if}
            <Button
              variant="plain"
              onclick={() => copy(entry.value)}
              >{t("dnsCopyValue")}</Button
            >
          </div>
        {/if}
      {/if}
    </section>
  {/each}
  {#if plan.settings}
    <section class="record" aria-label={t("mailTlsTitle")}>
      <h2>{t("mailTlsTitle")}</h2>
      {#if plan.mail_tls?.state === "active"}
        <p>{plan.settings.hostname} · {t(plan.mail_tls.hostname_matches ? "mailTlsMatch" : "mailTlsMismatch")}</p>
        <p>{t("tlsValidity_" + plan.mail_tls.validity.status)} · {new Date(plan.mail_tls.validity.expires_at * 1000).toLocaleString(lang)}</p>
      {:else}
        <p>{t(plan.mail_tls?.state === "inactive" ? "mailTlsInactive" : "overviewUnknown")}</p>
      {/if}
    </section>
    <p>{t("dnsInstructions")}</p>
    {#if checked.length}
      <p>{t("dnsLastChecked")} · {new Date(checked[0].checked_at * 1000).toLocaleString(lang)}</p>
    {/if}
    <DnsProviderGuide {t} bind:selected={provider} />
    {#if checked.length}
      <p role="status">{t("dnsCheckedCount")
        .replace("{verified}", String(plan.records.filter(record => resultFor(record)?.status === "verified").length))
        .replace("{total}", String(plan.records.length))}</p>
    {/if}
    {#each plan.records as raw}
      {@const record = providerRecord(raw, provider)}
      {@const result = resultFor(raw)}
      {@const state = verifying ? "verifying" : result?.status ?? "pending"}
      {@const help = verificationHelp(record.kind, state, result?.conflict)}
      <section class="record">
        <h2>
          {record.kind} · {t(
            "dns_" + state,
          )}
        </h2>
        <p>{t("dnsPurpose" + record.kind)}</p>
        {#if help}<p>{t(help)}</p>{/if}
        <div>{t("dnsFullName")} <code>{record.fqdn}</code></div>
        {#if record.relative_name !== null}<div>
            {t("dnsRelative")} <code>{record.relative_name || t("dnsLeaveEmpty")}</code>
          </div>{:else}<div>{t("dnsExternal")}</div>{/if}
        <div>{t("dnsValue")} <code>{record.value}</code></div>
        <div>{t("dnsTtlSeconds")} <code>{plan.ttl_seconds}</code></div>
        {#if record.priority !== null}<div>
            {t("dnsPriority")}
            {record.priority}
          </div>{/if}
        <div class="actions">
          <Button variant="plain" onclick={() => copy(record.fqdn)}
            >{t("dnsCopyFull")}</Button
          >
          {#if record.relative_name}<Button
              variant="plain"
              onclick={() => copy(record.relative_name!)}
              >{t("dnsCopyRelative")}</Button
            >{/if}
          <Button variant="plain" onclick={() => copy(record.value)}
            >{t("dnsCopyValue")}</Button
          >
        </div>
      </section>
    {/each}
    <div class="actions">
      <label>
        <input type="checkbox" checked={automatic} disabled={busy}
          onchange={(e) => {
            automatic = e.currentTarget.checked;
            attempts = 0;
            if (automatic) void act(verify);
          }} />
        {t("dnsAutoVerify")}
      </label>
      <Button variant="secondary" disabled={busy} onclick={() => act(verify)}
        >{t("dnsVerify")}</Button
      >
      <Button
        variant="secondary"
        onclick={() =>
          copy(copyRecords(plan, provider, { spf, dmarc: policy }))}>{t("dnsCopyAll")}</Button
      >
      <a href={"data:text/plain;charset=utf-8," + encodeURIComponent(setupGuide(plan, provider, { spf, dmarc: policy }, t, mx, { results: checked, locale: lang }))}
        download={plan.domain + "-dns.txt"}>{t("dnsDownloadGuide")}</a>
      {#if exportPolicies.spf || exportPolicies.dmarc}
        <Button variant="secondary" disabled={busy} onclick={() => act(exportCheckedZone)}>{t("dnsExport")}</Button>
      {:else}
        <a href={"/api/" + endpoint + "/zone"} download="mail.zone">{t("dnsExport")}</a>
      {/if}
    </div>
    {#if addresses.length}
      <section class="record" aria-label={t("dnsReverse")}>
        <h2>{t("dnsReverse")}</h2>
        <div>{t("dnsReverseHelp")}</div>
        <div>{t("dnsHost")} <code>{plan.settings.hostname}</code></div>
        {#each addresses as address}
          {@const result = reverseChecks.find(
            (check) =>
              check.address === address &&
              check.hostname === plan.settings?.hostname,
          )}
          {@const ptrHelp = verificationHelp("PTR", result?.ptr)}
          {@const forwardHelp = verificationHelp("forward", result?.forward_confirmation)}
          <div class="record">
            <strong>{address}</strong>
            <span
              >{t("dnsPtrMatch")} · {t(
                "dns_" +
                  (checkingReverse ? "verifying" : (result?.ptr ?? "pending")),
              )}</span
            >
            {#if ptrHelp}<p>{t(ptrHelp)}</p>{/if}
            <span
              >{t("dnsForwardMatch")} · {t(
                "dns_" +
                  (result?.forward_confirmation ??
                    (result ? "skipped" : "pending")),
              )}</span
            >
            {#if forwardHelp}<p>{t(forwardHelp)}</p>{/if}
          </div>
        {/each}
        <Button
          disabled={busy}
          variant="secondary"
          onclick={() => act(verifyReverse)}>{t("dnsCheckReverse")}</Button
        >
      </section>
    {/if}
  {/if}
  <section class="stack" aria-label={t("dnsOwnership")}>
    <h2>{t("dnsOwnership")}</h2>
    {#if plan.forwarding_ownership}
      {@const gate = plan.forwarding_ownership}
      <p>{t(gate.permitted ? "ownershipForwardAllowed" : "ownershipForwardBlocked")} ·
        <time datetime={new Date(gate.checked_at * 1000).toISOString()}>{new Date(gate.checked_at * 1000).toLocaleString(lang)}</time>
      </p>
      {#if gate.recheck.state === "scheduled"}
        <p>{t("ownershipRecheckAt")} <time datetime={new Date(gate.recheck.at * 1000).toISOString()}>{new Date(gate.recheck.at * 1000).toLocaleString(lang)}</time></p>
      {:else}
        <p>{t("ownershipRecheck_" + gate.recheck.state)}</p>
      {/if}
      <Button variant="secondary" disabled={busy} onclick={()=>act(refreshOwnership)}>{t("refreshMail")}</Button>
    {/if}
    {#if ownership}
      <p>{t("dnsOwnershipHelp")}</p>
      <div>TXT · <code>{ownership.record.fqdn}</code>
        <Button variant="secondary" disabled={busy} onclick={()=>act(()=>copy(ownership!.record.fqdn))}>{t("dnsCopyFull")}</Button>
      </div>
      {#if ownership.record.relative_name}
        <div>{t("dnsRelative")} <code>{ownership.record.relative_name}</code>
          <Button variant="secondary" disabled={busy} onclick={()=>act(()=>copy(ownership!.record.relative_name!))}>{t("dnsCopyRelative")}</Button>
        </div>
      {/if}
      <div>{t("dnsValue")} <code>{providerRecord(ownership.record, provider).value}</code>
        <Button variant="secondary" disabled={busy} onclick={()=>act(()=>copy(providerRecord(ownership!.record, provider).value))}>{t("dnsCopyValue")}</Button>
      </div>
      <Button disabled={busy} onclick={()=>act(checkOwnership)}>{t("dnsVerifyOwnership")}</Button>
      {#if ownershipStatus}<p role="status">{t("dns_" + ownershipStatus)}</p>{/if}
      {#if ownership.verified_at}<p>{t("dnsLastOwnership")} {new Date(ownership.verified_at * 1000).toLocaleString(lang)}</p>{/if}
    {:else}
      <Button variant="secondary" disabled={busy} onclick={()=>act(async()=>{plan.ownership = await api(endpoint + "/ownership", "POST");})}>{t("dnsShowProof")}</Button>
    {/if}
  </section>
  {#if notice && notice !== "dnsSaved"}<p role="status">{t(notice)}</p>{/if}
</div>

<style>
  .record {
    min-width: 0;
    padding-block: var(--space-md);
    border-top: var(--size-border) solid var(--color-border);
    display: grid;
    gap: var(--space-sm);
  }
  .policy-result {
    display: flex;
    align-items: baseline;
    gap: var(--space-md);
    min-width: 0;
    overflow-x: auto;
    padding: var(--space-sm) var(--space-md);
    border-radius: var(--radius-md);
    background: var(--color-surface);
    white-space: nowrap;
  }
  .policy-result > * { flex: none; }
  .record-type {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    font-weight: var(--text-body-bold-weight);
  }
  .policy-value { margin-inline-start: auto; }
  h2 {
    margin: 0;
    font-size: var(--text-callout-size);
  }
</style>
