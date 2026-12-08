<script module lang="ts">
  export type DailyTraffic = { utc_day: number; received: number; submitted: number; forwarded_deliveries?: number; spam_deliveries: number | null };
  export const trafficKinds = ["received", "submitted", "spam_deliveries"] as const;
  export function trafficDate(day: DailyTraffic, lang: string) {
    return new Date(day.utc_day * 86400000).toLocaleDateString(lang, { timeZone: "UTC", month: "short", day: "numeric" });
  }
</script>
<script lang="ts">
  let {days, lang, t}: {days: DailyTraffic[]; lang: string; t: (key: string) => string} = $props();
  const showForwarded = $derived(days.some(day => day.forwarded_deliveries !== undefined));
</script>
<div class="TrafficTable">
  <table>
    <thead><tr><th scope="col">{t("trafficDay")}</th>
      {#each trafficKinds as kind, k}<th scope="col"><span class="swatch k{k}" aria-hidden="true"></span>{t("traffic_" + kind)}</th>{/each}
      {#if showForwarded}<th scope="col">{t("traffic_forwarded_deliveries")}</th>{/if}
    </tr></thead>
    <tbody>
      {#each days as day (day.utc_day)}
        <tr><th scope="row">{trafficDate(day, lang)}</th>
          {#each trafficKinds as kind}
            {@const count = day[kind]}
            <td>{count === null ? t("overviewUnknown") : count.toLocaleString(lang)}</td>
          {/each}
          {#if showForwarded}<td>{day.forwarded_deliveries?.toLocaleString(lang) ?? t("overviewUnknown")}</td>{/if}
        </tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  .TrafficTable {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
  }
  th,
  td {
    padding: var(--space-sm) var(--space-md);
    border-bottom: var(--size-border) solid var(--color-border);
    text-align: end;
    font-variant-numeric: tabular-nums;
  }
  th:first-child {
    text-align: start;
  }
  thead th {
    overflow-wrap: normal;
    white-space: nowrap;
    vertical-align: bottom;
    color: var(--color-text-secondary);
    font-weight: var(--text-body-weight);
  }
  tbody th {
    font-weight: var(--text-body-weight);
    color: var(--color-text-secondary);
    white-space: nowrap;
  }
  tbody tr:last-child > * {
    border-bottom: 0;
  }
  .swatch {
    display: inline-block;
    width: var(--space-sm);
    height: var(--space-sm);
    margin-inline-end: var(--space-xs);
    border-radius: var(--radius-sm);
  }
  .k0 { background: var(--color-chart1); }
  .k1 { background: var(--color-chart2); }
  .k2 { background: var(--color-chart3); }
</style>
