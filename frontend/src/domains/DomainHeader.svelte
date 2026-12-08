<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import DomainFavicon from "./DomainFavicon.svelte";
  import Icon from "../design/DesignIcon.svelte";
  import type { Domain } from "../services/domain-directory";
  let { domain, hostname, t, disabled = false, back, openWizard }: {
    domain: Domain;
    hostname: string | null;
    t: (key: string) => string;
    disabled?: boolean;
    back: () => void;
    openWizard?: () => void;
  } = $props();
</script>

<div class="DomainHeader">
  <div class="bar">
    <button type="button" class="back" {disabled} onclick={back}>
      <Icon name="chevronLeft" />{t("domainList")}
    </button>
  </div>
  <div class="hero">
    <span class="mark"><DomainFavicon name={domain.name} domainId={domain.id} large /></span>
    <span class="title">
      <strong>{domain.name}</strong>
      <span class:missing={!hostname}>{hostname ?? t("clientHostMissing")}</span>
    </span>
    {#if openWizard}<Button icon="wand" variant="secondary" size="small" label={t("wizardResume")} {disabled} onclick={openWizard}/>{/if}
  </div>
</div>

<style>
  .DomainHeader {
    display: grid;
    gap: var(--space-lg);
    min-width: 0;
    margin-bottom: var(--space-xl);
    padding-bottom: var(--space-xl);
    border-bottom: var(--size-border) solid var(--color-divider);
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-sm);
    min-width: 0;
  }
  .back {
    display: inline-flex;
    align-items: center;
    gap: var(--space-xs);
    min-height: var(--size-hit-touch);
    padding: 0 var(--space-md) 0 var(--space-sm);
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--color-brand-accent);
    font: inherit;
    white-space: nowrap;
    cursor: pointer;
  }
  .back:hover:not(:disabled) {
    background: var(--color-soft);
  }
  .back:disabled {
    cursor: wait;
  }
  .hero {
    display: flex;
    align-items: center;
    gap: var(--space-lg);
    min-width: 0;
  }
  .mark {
    display: grid;
    flex: none;
    place-items: center;
    width: var(--space-xxxl);
    height: var(--space-xxxl);
    overflow: hidden;
    border-radius: var(--radius-lg);
    color: var(--color-brand-accent);
  }
  .title {
    flex: 1;
    display: grid;
    gap: var(--space-xs);
    min-width: 0;
  }
  strong,
  .title span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  strong {
    font-size: var(--text-title-size);
    line-height: var(--text-title-line);
    font-weight: var(--text-title-weight);
  }
  .title span {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .missing::before {
    content: "! ";
    color: var(--color-warning);
    font-weight: var(--text-body-bold-weight);
  }
</style>
