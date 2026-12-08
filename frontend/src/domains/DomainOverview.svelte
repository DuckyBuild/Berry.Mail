<script lang="ts">
  import Card from "../design/DesignCard.svelte";
  import Badge from "../design/DesignBadge.svelte";
  import { createSectionLoader, setSectionLoader } from "./section-loader";
  import type { Snippet } from "svelte";
  import DeletionButton from "./DeletionButton.svelte";
  import ActivationButton from "./ActivationButton.svelte";
  import { formatBytes } from "../services/format";
  import type { DomainSummary } from "../services/domain-directory";

  let { domain = $bindable(), serverAdmin, lang, t, busy, act, refresh, children }: {
    domain: DomainSummary;
    serverAdmin: boolean;
    lang: string;
    t: (key: string) => string;
    busy: boolean;
    refresh: () => Promise<void>;
    act: (fn: () => Promise<void>) => Promise<void>;
    children: Snippet;
  } = $props();
  setSectionLoader(createSectionLoader());
</script>

<div class="DomainOverview">
  <Card icon="domains" title={t("domainStatus")}>
    {#snippet actions()}
      {#if !domain.active}<Badge tone="danger">{t("inactive")}</Badge>{/if}
    {/snippet}
    <table class="facts" aria-label={t("domainStatus")}>
      <tbody>
        <tr><th scope="row">{t("dnsHost")}</th><td class:missing={!domain.mail_hostname}>{domain.mail_hostname || t("clientHostMissing")}</td></tr>
        <tr><th scope="row">{t("dnsOwnership")}</th><td class:missing={domain.ownership_verified_at === null}>
          {#if domain.ownership_verified_at !== null}{t("dnsLastOwnership")} · {new Date(domain.ownership_verified_at * 1000).toLocaleString(lang)}{:else}{t("ownershipUnverified")}{/if}
        </td></tr>
        <tr><th scope="row">{t("accounts")}</th><td>{domain.account_count.toLocaleString(lang)}</td></tr>
        <tr><th scope="row">{t("overviewMailbox")}</th><td>{formatBytes(domain.used, lang)}</td></tr>
        <tr><th scope="row">{t("limitsToday")}</th><td>{domain.sent_today.toLocaleString(lang)}</td></tr>
      </tbody>
    </table>
  </Card>
  {@render children()}
  {#if serverAdmin}<div class="danger">
    <ActivationButton scope="domains" id={domain.id} name={domain.name} bind:active={domain.active} {t} {busy} {act}/>
    <DeletionButton scope="domains" id={domain.id} name={domain.name} accountCount={domain.account_count} membership={domain.membership} {busy} {act} {t} {refresh}/>
  </div>{/if}
</div>

<style>
  .DomainOverview {
    display: grid;
    gap: var(--space-xl);
    min-width: 0;
  }
  .facts {
    width: 100%;
    table-layout: fixed;
    border-collapse: collapse;
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
  }
  .facts th, .facts td {
    padding-block: var(--space-md);
    overflow-wrap: anywhere;
  }
  .facts th {
    padding-inline-end: var(--space-md);
    text-align: start;
    font-weight: inherit;
    color: var(--color-text-secondary);
  }
  .facts td {
    text-align: end;
    font-variant-numeric: tabular-nums;
  }
  .facts tr + tr { border-top: var(--size-border) solid var(--color-divider); }
  .facts tr:first-child > * { padding-top: 0; }
  .facts tr:last-child > * { padding-bottom: 0; }
  .missing { color: var(--color-warning); }
  .danger {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-sm);
    padding-top: var(--space-lg);
    border-top: var(--size-border) solid var(--color-divider);
  }
</style>
