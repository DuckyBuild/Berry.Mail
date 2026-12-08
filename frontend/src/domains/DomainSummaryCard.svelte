<script lang="ts">
  import DomainFavicon from "./DomainFavicon.svelte";
  import Icon from "../design/DesignIcon.svelte";
  import Badge from "../design/DesignBadge.svelte";
  import { formatBytes } from "../services/format";
  import type { DomainSummary } from "../services/domain-directory";
  let { domain, lang, t, disabled = false, open, reorderable, highlighted, dragstart, dragover, drop, dragend, keydown }: {
    domain: DomainSummary;
    lang: string;
    t: (key: string) => string;
    disabled?: boolean;
    open: () => void;
    reorderable: boolean;
    highlighted: boolean;
    dragstart: (event: DragEvent & {currentTarget: HTMLButtonElement}) => void;
    dragover: (event: DragEvent) => void;
    drop: (event: DragEvent) => void;
    dragend: () => void;
    keydown: (event: KeyboardEvent) => void;
  } = $props();
  const id = $props.id();
  const verified = $derived(domain.ownership_verified_at !== null);
</script>

<!-- 카드 전체를 누르면 상세로 간다. 이름 단추가 카드 크기로 늘어나 누르는 영역이 된다. -->
<section class="DomainSummaryCard" class:inactive={!domain.active} class:highlighted aria-labelledby={id}>
  <div class="head">
    <span class="mark"><DomainFavicon name={domain.name} domainId={domain.id} /></span>
    <span class="title">
      <h2 {id}><button type="button" class="open" {disabled} onclick={open} draggable={reorderable} ondragstart={dragstart} ondragover={dragover} ondrop={drop} ondragend={dragend} onkeydown={keydown} aria-keyshortcuts="Alt+ArrowLeft Alt+ArrowRight Alt+ArrowUp Alt+ArrowDown">{domain.name}</button></h2>
      <span class="sub" class:missing={!domain.mail_hostname}>{domain.mail_hostname ?? t("clientHostMissing")}</span>
    </span>
    {#if !domain.active}<Badge tone="danger">{t("inactive")}</Badge>{/if}
    <span class="go"><Icon name="chevronRight" /></span>
  </div>
  <dl class="metrics">
    <div><dt>{t("accounts")}</dt><dd>{domain.account_count.toLocaleString(lang)}</dd></div>
    <div><dt>{t("overviewMailbox")}</dt><dd>{formatBytes(domain.used, lang)}</dd></div>
  </dl>
  <div class="foot" class:missing={!verified}>
    {t("dnsOwnership")} · {#if verified}{new Date(domain.ownership_verified_at! * 1000).toLocaleDateString(lang)}{:else}{t("ownershipUnverified")}{/if}
  </div>
</section>

<style>
  .DomainSummaryCard {
    position: relative;
    display: grid;
    gap: var(--space-lg);
    min-width: 0;
    padding: var(--space-lg) var(--space-lg) 0;
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xxl);
    box-shadow: var(--glass-shadow);
    transition: transform var(--motion-fast) var(--easing-standard);
  }
  /* 누를 수 있는 카드는 포인터를 올리면 블루베리 색으로 살짝 떠오른다. */
  .DomainSummaryCard:hover {
    background: var(--tint-berry);
    transform: translateY(calc(var(--size-rim) * -1));
  }
  .open[draggable="true"] { cursor: grab; }
  .open[draggable="true"]:active { cursor: grabbing; }
  .DomainSummaryCard.highlighted, .DomainSummaryCard:focus-within {
    outline: var(--size-focus-ring) solid var(--color-focus);
    outline-offset: var(--size-border);
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-md);
    min-width: 0;
  }
  .mark {
    display: grid;
    overflow: hidden;
    flex: none;
    place-items: center;
    width: var(--size-control);
    height: var(--size-control);
    border-radius: var(--radius-md);
    color: var(--color-brand-accent);
  }
  .title {
    display: grid;
    flex: 1;
    gap: var(--space-xs);
    min-width: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--text-callout-size);
    line-height: var(--text-callout-line);
    font-weight: var(--text-overline-weight);
  }
  .open {
    display: block;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--color-text);
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .open:focus-visible {
    outline: none;
  }
  .open::after {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
  }
  .open:disabled {
    cursor: wait;
  }
  .sub,
  .foot,
  dt,
  dd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub,
  .foot {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .missing::before {
    content: "! ";
    color: var(--color-warning);
    font-weight: var(--text-body-bold-weight);
  }
  .go {
    display: inline-flex;
    color: var(--color-text-secondary);
  }
  .metrics {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-sm);
    margin: 0;
  }
  .metrics div {
    display: grid;
    align-content: space-between;
    gap: var(--space-xs);
    min-width: 0;
  }
  .metrics div:last-child {
    text-align: end;
  }
  dt {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  dd {
    margin: 0;
    font-size: var(--text-title-size);
    line-height: var(--text-title-line);
    font-weight: var(--text-title-weight);
    font-variant-numeric: tabular-nums;
  }
  .foot {
    padding: var(--space-md) 0;
    border-top: var(--size-border) solid var(--color-divider);
  }
  @media (prefers-reduced-motion: reduce) {
    .DomainSummaryCard {
      transition: none;
    }
  }
</style>
