<script module lang="ts">
  export const queueStates = ["pending", "sending", "delivered", "failed", "cancelled"] as const;
  export type QueueTotals = Record<(typeof queueStates)[number], number>;
</script>
<script lang="ts">
  let {totals, lang, t}: {totals: QueueTotals; lang: string; t: (key: string) => string} = $props();
  const sum = $derived(queueStates.reduce((all, state) => all + totals[state], 0));
</script>

<div class="QueueSummary">
  <div class="total">
    <span>{t("overviewQueueTotal")}</span>
    <strong>{sum.toLocaleString(lang)}</strong>
  </div>
  <div class="bar" aria-hidden="true">
    {#each queueStates as state}
      {#if totals[state]}<span class="segment {state}" style:flex-grow={totals[state]}></span>{/if}
    {/each}
  </div>
  <dl>
    {#each queueStates as state}<div class="row">
        <dt><span class="dot {state}" aria-hidden="true"></span>{t("queue_" + state)}</dt>
        <dd>{totals[state].toLocaleString(lang)}</dd>
      </div>{/each}
  </dl>
</div>

<style>
  .QueueSummary {
    display: grid;
    gap: var(--space-md);
  }
  .total {
    display: flex;
    flex-direction: column-reverse;
    gap: var(--space-xs);
    color: var(--color-text-secondary);
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .total strong {
    color: var(--color-text);
    font-family: var(--font-family);
    font-size: var(--text-display-size);
    line-height: var(--text-display-line);
    font-weight: var(--text-display-weight);
    font-variant-numeric: tabular-nums;
  }
  .bar {
    display: flex;
    gap: var(--space-xs);
    block-size: var(--space-lg);
    border-radius: var(--radius-sm);
    background: var(--color-border);
    overflow: hidden;
  }
  .segment {
    flex-basis: 0;
    min-inline-size: var(--space-xs);
    border-radius: var(--radius-sm);
  }
  dl {
    display: grid;
    margin: 0;
  }
  .row {
    padding-block: var(--space-sm);
    border-bottom: var(--size-border) solid var(--color-border);
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
  }
  .row:last-child {
    border-bottom: 0;
  }
  dt {
    display: flex;
    align-items: center;
    gap: var(--space-sm);
  }
  dd {
    margin: 0;
    font-weight: var(--text-body-bold-weight);
    font-variant-numeric: tabular-nums;
  }
  .dot {
    width: var(--space-xl);
    height: var(--space-lg);
    border-radius: var(--radius-sm);
  }
  .pending { background: var(--color-warning); }
  .sending { background: var(--color-primary); }
  .delivered { background: var(--color-success); }
  .failed { background: var(--color-danger); }
  .cancelled { background: var(--color-border-strong); }
</style>
