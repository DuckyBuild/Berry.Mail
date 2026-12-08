<script module lang="ts">
  export type Destination = { domain_verification_required?: boolean; enabled: boolean; verified: string | null; pending: string | null; expires_at: number | null };
  import type { Listener } from "./clientEndpoint";
  export type Settings = {
    email: string;
    app_password_required: boolean;
    storage: { used: string; limit: string | null };
    hostname: string | null;
    imap: Listener[];
    submission: Listener[];
  };
</script>

<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { formatUnit } from "../services/format";
  import { clientEndpoint } from "./clientEndpoint";
  import { api } from "../services/api";
  import Field from "../design/DesignTextField.svelte";
  import Button from "../design/DesignButton.svelte";
  import { copyText } from "../services/clipboard";
  let {
    settings, destination = $bindable(), busy, act, error,
    t, lang,
    close,
  }: { lang: string; settings: Settings; destination: Destination; busy: boolean; error: string; act: (fn: () => Promise<void>) => Promise<void>; t: (key: string) => string; close: () => void } =
    $props();
  let notice = $state("");
  let address = $state(""), code = $state("");
  const route = "mail/forward-destination";
  async function requestCode() {
    await api(route, "POST", {address: address.trim()});
    address = ""; code = "";
    destination = await api<Destination>(route);
  }
  async function toggleForwarding() {
    if (destination.enabled) await api(route + "/active", "DELETE");
    else await api(route + "/active", "POST", {address: destination.verified});
    destination = await api<Destination>(route);
  }
  async function clearDestination(pendingOnly = false) {
    if (pendingOnly) await api(route + "/pending", "DELETE", {address: destination.pending});
    else await api(route, "DELETE");
    code = "";
    destination = await api<Destination>(route);
  }
  async function confirmCode() {
    await api(route + "/confirm", "POST", {code: code.trim()});
    code = "";
    destination = await api<Destination>(route);
  }
  const used = $derived(BigInt(settings.storage.used));
  const limit = $derived(settings.storage.limit === null ? null : BigInt(settings.storage.limit));
  const authHelp = $derived(t(settings.app_password_required ? "clientAppAuth" : "clientAuth"));
  const services = ["imap", "submission"] as const;
  async function copy() {
    const lines = [t("username") + " · " + settings.email, authHelp];
    for (const service of services) {
      if (!settings[service].length)
        lines.push(t(service) + " · " + t("clientDisabled"));
      for (const row of settings[service]) {
        lines.push(
          t(service) +
            " · " +
            clientEndpoint(row, t) +
            (row.local_host ? " · " + t("clientLoopback") : ""),
        );
      }
    }
    notice = await copyText(lines.join("\n"));
  }
</script>

<section>
  <PageTitle title={t("clientSettings")}/>
  <p>{t("username")} · <code>{settings.email}</code></p>
  <p>{authHelp}</p>
  {#each services as service}
    <h2>{t(service)}</h2>
    {#each settings[service] as row}
      <p>
        <code>{clientEndpoint(row, t)}</code>{#if row.local_host}
          · {t("clientLoopback")}{/if}
      </p>
    {:else}
      <p>{t("clientDisabled")}</p>
    {/each}
  {/each}
  {#if settings.imap.length || settings.submission.length}
    <p>{t("clientNetworkHelp")}</p>
    <Button variant="secondary" onclick={copy}>{t("clientCopy")}</Button>
    {#if notice}<p role="status">{t(notice)}</p>{/if}
  {/if}
  <h2>{t("mailboxStorage")}</h2>
  <p>{t("limitsUsed")} · {formatUnit(used, "byte", lang)}</p>
  <p>{t("limitsStorage")} · {limit === null ? t("noStorageLimit") : formatUnit(limit, "byte", lang)}</p>
  {#if limit !== null}
    <p>{t("mailboxAvailable")} · {formatUnit(limit > used ? limit - used : 0n, "byte", lang)}</p>
  {/if}
  <h2>{t("forwardDestination")}</h2>
  {#if destination.domain_verification_required}<p>{t("forwarding_domain_unverified")}</p>{/if}
  {#if destination.verified}<p>{t("dns_verified")} · {destination.verified}</p>
    <Button variant="secondary" disabled={busy || destination.domain_verification_required} onclick={()=>act(toggleForwarding)}>{t(destination.enabled ? "forwardDisable" : "forwardEnable")}</Button>
  {/if}
  <form onsubmit={(e)=>{e.preventDefault();void act(requestCode);}}>
    <Field type="email" label={t("forwardAddress")} bind:value={address} disabled={busy} />
    <Button type="submit" disabled={busy || destination.domain_verification_required || !address.trim()}>{t("forwardSendCode")}</Button>
  </form>
  {#if destination.pending}
    <p>{t("forwardPending")} · {destination.pending}</p>
    <form onsubmit={(e)=>{e.preventDefault();void act(confirmCode);}}>
      <Field label={t("forwardCode")} bind:value={code} disabled={busy}/>
      <Button type="submit" disabled={busy || destination.domain_verification_required || !code.trim()}>{t("forwardConfirm")}</Button>
    </form>
    <Button variant="secondary" disabled={busy} onclick={()=>act(()=>clearDestination(true))}>{t("forwardCancelRequest")}</Button>
  {/if}
  {#if destination.verified}
    <Button variant="secondary" disabled={busy} onclick={()=>act(clearDestination)}>{t("forwardClear")}</Button>
  {/if}
  {#if error}<p role="alert">{t(error)}</p>{/if}
  <Button variant="plain" disabled={busy} onclick={close}>{t("back")}</Button>
</section>
