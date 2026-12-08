<script lang="ts">
  import Card from "../DesignCard.svelte";
  import type { IconName } from "../DesignIcon.svelte";
  let { title, icon, rows }: { title: string; icon: IconName; rows: string[][] } = $props();
</script>

<Card {title} {icon}>
  <dl>
    {#each rows as [label, value]}
      <div><dt>{label}</dt><dd>{value}</dd></div>
    {/each}
  </dl>
</Card>

<style>
  dl, dd { margin: 0; }
  dl > div {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: var(--space-sm);
    padding-block: var(--space-md);
    border-bottom: var(--size-border) solid var(--color-divider);
  }
  dl > div:first-child { padding-top: 0; }
  dl > div:last-child { padding-bottom: 0; border-bottom: 0; }
  dt { color: var(--color-text-secondary); word-break: keep-all; }
  dd {
    margin-inline-start: auto;
    font-size: var(--text-title-size);
    font-weight: var(--text-body-bold-weight);
    font-variant-numeric: tabular-nums;
    overflow-wrap: anywhere;
  }
</style>
