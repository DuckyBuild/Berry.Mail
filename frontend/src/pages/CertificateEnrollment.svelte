<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import { api, ApiError } from "../services/api";

  let { t, previous, refresh, expired }: {
    t: (key: string) => string;
    previous: { hostnames: string[]; http_challenge_address: string | null; staging: boolean } | null;
    refresh: () => Promise<void>;
    expired: () => void;
  } = $props();
  let editing = $state(false), saving = $state(false), agreed = $state(false);
  let names = $state(""), address = $state(""), staging = $state(true), error = $state("");

  function open() {
    names = previous?.hostnames.join(", ") ?? "";
    address = previous?.http_challenge_address ?? "0.0.0.0:80";
    staging = previous?.staging ?? true;
    agreed = false;
    error = "";
    editing = true;
  }

  function selectAuthority(value: string) {
    staging = value === "staging";
    agreed = false;
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (saving || !agreed) return;
    saving = true;
    error = "";
    try {
      await api("tls/enrollment", "PUT", {
        hostnames: names.trim().split(/[,\s]+/),
        http_challenge_address: address.trim(),
        staging,
        agree_tos: agreed,
      });
      editing = false;
      await refresh();
    } catch (e) {
      if (e instanceof ApiError && (e.status === 401 || e.status === 403)) expired();
      else error = e instanceof ApiError ? e.code : "network";
    } finally {
      saving = false;
    }
  }
</script>

{#if editing}
  <form onsubmit={save}>
    <Field label={t("acmeNames")} bind:value={names} disabled={saving}/>
    <Field label={t("acmeHttp")} bind:value={address} disabled={saving}/>
    <Dropdown
      label={t("acmeMode")}
      options={[{ value: "staging", name: t("acmeStaging") }, { value: "production", name: t("acmeProduction") }]}
      selected={staging ? "staging" : "production"}
      change={selectAuthority}
      disabled={saving}
    />
    <p>{t("acmeEnrollmentHelp")}</p>
    <label><input type="checkbox" bind:checked={agreed} disabled={saving}/> {t("acmeConsent")}</label>
    <a href="https://letsencrypt.org/repository/" target="_blank" rel="noreferrer">{t("acmeAgreement")}</a>
    {#if error}<p role="alert">{t(error)}</p>{/if}
    <Button type="submit" disabled={saving || !agreed || !names.trim() || !address.trim()}>{t("acmeEnroll")}</Button>
    <Button variant="plain" disabled={saving} onclick={() => editing = false}>{t("cancelEdit")}</Button>
  </form>
{:else}
  <Button variant="secondary" onclick={open}>{t("acmeConfigure")}</Button>
{/if}

<style>
  form {
    display: grid;
    gap: var(--space-sm);
  }
</style>
