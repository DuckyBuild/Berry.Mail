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
    <div class="facts">
      <div class:missing={!domain.mail_hostname}>{#if domain.mail_hostname}{t("dnsHost")} · {domain.mail_hostname}{:else}{t("clientHostMissing")}{/if}</div>
      <div class:missing={domain.ownership_verified_at === null}>{t("dnsOwnership")} · {#if domain.ownership_verified_at !== null}{t("dnsLastOwnership")} · {new Date(domain.ownership_verified_at * 1000).toLocaleString(lang)}{:else}{t("ownershipUnverified")}{/if}</div>
      <div>{t("accounts")} · {domain.account_count.toLocaleString(lang)}</div>
      <div>{t("overviewMailbox")} · {formatBytes(domain.used, lang)}</div>
      <div>{t("limitsToday")} · {domain.sent_today.toLocaleString(lang)}</div>
    </div>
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
    display: grid;
    gap: var(--space-xs);
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
    color: var(--color-text-secondary);
  }
  .missing::before {
    content: "! ";
    color: var(--color-warning);
    font-weight: var(--text-body-bold-weight);
  }
  .danger {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-sm);
    padding-top: var(--space-lg);
    border-top: var(--size-border) solid var(--color-divider);
  }
</style>
