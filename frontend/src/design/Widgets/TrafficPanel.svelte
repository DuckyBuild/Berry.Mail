<script lang="ts">
  import type { Snippet } from "svelte";
  import DesignCard from "../DesignCard.svelte";
  import TrafficChart from "./TrafficChart.svelte";
  import TrafficTable, { type DailyTraffic } from "./TrafficTable.svelte";
  let {days, lang, t, actions, borderless = false}: {
    days: DailyTraffic[];
    lang: string;
    t: (key: string) => string;
    actions?: Snippet;
    borderless?: boolean;
  } = $props();
</script>

<DesignCard {borderless} icon="queue" title={t("overviewTraffic")} wide subtitle={t("eyebrowTraffic")} {actions}>
  <TrafficChart {days} {lang} {t}/>
  <TrafficTable {days} {lang} {t}/>
</DesignCard>
