<script module lang="ts">
  export type MonthlyUsage = { month: string; deliveries: number; complete: boolean };
</script>
<script lang="ts">
  import DesignCard from "../design/DesignCard.svelte";
  let {months, lang, t}: {months: MonthlyUsage[]; lang: string; t: (key: string) => string} = $props();
  const date = $derived(new Intl.DateTimeFormat(lang, { year: "numeric", month: "long", timeZone: "UTC" }));
</script>

<DesignCard title={t("monthlyForwarding")} wide>
  <dl>
    {#each months as item (item.month)}
      <dt>{date.format(new Date(item.month + "-01T00:00:00Z"))}</dt>
      <dd>{item.deliveries.toLocaleString(lang)}{#if !item.complete} · {t("partialMonth")}{/if}</dd>
    {/each}
  </dl>
</DesignCard>

<style>
  dl { display: grid; grid-template-columns: 1fr auto; gap: var(--space-sm); margin: 0; }
  dd { margin: 0; text-align: end; font-variant-numeric: tabular-nums; }
</style>
