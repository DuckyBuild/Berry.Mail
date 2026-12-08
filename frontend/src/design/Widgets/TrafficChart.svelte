<script lang="ts">
  import { trafficDate, trafficKinds, type DailyTraffic } from "./TrafficTable.svelte";
  let {days, lang, t}: {days: DailyTraffic[]; lang: string; t: (key: string) => string} = $props();
  // 축 눈금이 1·2·5 단위로 떨어지도록 최댓값을 올림한다.
  function niceCeiling(value: number) {
    if (value <= 4) return 4;
    const power = 10 ** Math.floor(Math.log10(value));
    const step = [1, 2, 5, 10].find(s => value <= s * power) ?? 10;
    return step * power;
  }
  const peak = $derived(niceCeiling(Math.max(0, ...days.flatMap(day => trafficKinds.map(kind => day[kind] ?? 0)))));
  const ticks = $derived([peak, peak / 2, 0]);
  const totals = $derived(trafficKinds.map(kind => days.some(day => day[kind] !== null)
    ? days.reduce((sum, day) => sum + (day[kind] ?? 0), 0) : null));
  let area: HTMLDivElement;
  let pointerX = $state(0), pointerY = $state(0);
  let tipWidth = $state(0), tipHeight = $state(0);
  function point(event: PointerEvent, index: number) {
    const bounds = area.getBoundingClientRect();
    pointerX = event.clientX - bounds.left;
    pointerY = event.clientY - bounds.top;
    hovered = index;
  }
  let hovered = $state<number | null>(null);
</script>

<div class="TrafficChart">
  <ul class="legend" aria-label={t("trafficWeekTotal")}>
    {#each trafficKinds as kind, k}
      <li>
        <span class="swatch k{k}" aria-hidden="true"></span>
        <span class="name" title={t("traffic_" + kind)}>{t("traffic_" + kind)}</span>
        <strong>{totals[k] === null ? t("overviewUnknown") : totals[k]!.toLocaleString(lang)}</strong>
      </li>
    {/each}
  </ul>
  <div class="plot" aria-hidden="true">
    <div class="axis">
      {#each ticks as tick, i}<span style:top={i * 50 + "%"}>{tick.toLocaleString(lang)}</span>{/each}
    </div>
    <div class="area" bind:this={area}>
      {#each ticks as _, i}<span class="grid" style:top={i * 50 + "%"}></span>{/each}
      <div class="columns" style:grid-template-columns={"repeat(" + Math.max(1, days.length) + ", minmax(0, 1fr))"}>
        {#each days as day, i (day.utc_day)}
          <div class="column" role="presentation" class:active={hovered === i}
            onpointerenter={(event) => point(event, i)} onpointermove={(event) => point(event, i)} onpointerleave={() => hovered = null}>
            <div class="bars">
              {#each trafficKinds as kind, k}
                {@const count = day[kind]}
                <span class="bar k{k}" class:empty={!count} style:block-size={(count ?? 0) / peak * 100 + "%"}></span>
              {/each}
            </div>
          </div>
        {/each}
      </div>
      {#if hovered !== null && days[hovered]}
        {@const day = days[hovered]}
        <div class="tip" bind:offsetWidth={tipWidth} bind:offsetHeight={tipHeight}
          style:--x={pointerX + "px"} style:--y={pointerY + "px"}
          style:--w={tipWidth + "px"} style:--h={tipHeight + "px"}>
          <strong>{trafficDate(day, lang)}</strong>
          {#each trafficKinds as kind, k}
            <span class="tip-row"><span class="swatch k{k}"></span>{t("traffic_" + kind)}
              <b>{day[kind] === null ? t("overviewUnknown") : day[kind]!.toLocaleString(lang)}</b></span>
          {/each}
        </div>
      {/if}
    </div>
    <div class="labels" style:grid-template-columns={"repeat(" + Math.max(1, days.length) + ", minmax(0, 1fr))"}>
      {#each days as day (day.utc_day)}<span>{trafficDate(day, lang)}</span>{/each}
    </div>
  </div>
</div>

<style>
  .TrafficChart {
    display: grid;
    gap: var(--space-xl);
  }
  /* 범례는 항상 한 줄이다. 칸을 똑같이 나누고 긴 이름은 끝을 줄인다. */
  .legend {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, 1fr);
    gap: var(--space-sm);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .legend li {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    column-gap: var(--space-md);
    padding: var(--space-sm) var(--space-lg) var(--space-sm) var(--space-sm);
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xl);
    box-shadow: var(--glass-shadow-flat);
  }
  .legend .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    color: var(--color-text-secondary);
  }
  .legend .swatch {
    grid-row: span 2;
    width: var(--space-xxl);
    height: var(--space-xl);
    border-radius: var(--radius-md);
  }
  .legend strong {
    grid-column: 2;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-title-size);
    line-height: var(--text-title-line);
    font-weight: var(--text-title-weight);
    font-variant-numeric: tabular-nums;
  }
  /* 좁은 화면에서는 색 견본을 이름 앞 작은 점으로 줄이고, 칸은 이름 길이만큼 나눠 이름 자리를 넓힌다. */
  @media (max-width: 600px) {
    .legend {
      display: flex;
    }
    .legend li {
      flex: 1 1 auto;
      min-width: 0;
      column-gap: var(--space-xs);
      padding: var(--space-sm);
    }
    .legend .swatch {
      grid-row: auto;
      width: var(--space-sm);
      height: var(--space-sm);
      border-radius: var(--radius-sm);
    }
    .legend strong {
      grid-column: 1 / -1;
    }
  }
  .swatch {
    display: inline-block;
    width: var(--space-sm);
    height: var(--space-sm);
    border-radius: var(--radius-sm);
  }
  .k0 { background: var(--color-chart1); }
  .k1 { background: var(--color-chart2); }
  .k2 { background: var(--color-chart3); }
  .plot {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    column-gap: var(--space-md);
    row-gap: var(--space-sm);
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    color: var(--color-text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .axis {
    position: relative;
    min-width: var(--space-xl);
    text-align: end;
  }
  .axis span {
    position: absolute;
    inset-inline-end: 0;
    transform: translateY(-50%);
  }
  .area {
    position: relative;
    block-size: calc(var(--space-xxxl) * 4);
  }
  .grid {
    position: absolute;
    inset-inline: 0;
    border-top: var(--size-border) solid var(--color-border);
  }
  .grid:last-of-type {
    border-top-color: var(--color-border-strong);
  }
  .columns,
  .labels {
    display: grid;
  }
  .columns {
    position: absolute;
    inset: 0;
  }
  .labels {
    grid-column: 2;
    text-align: center;
  }
  .labels span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .column {
    position: relative;
    border-radius: var(--radius-md);
    transition: background var(--motion-fast) var(--easing-standard);
  }
  .column.active {
    background: var(--color-surface);
  }
  .bars {
    position: absolute;
    inset: 0 var(--space-xs);
    display: flex;
    align-items: flex-end;
    justify-content: center;
    gap: calc(var(--size-border) * 2);
  }
  .bar {
    flex: 0 1 var(--space-lg);
    min-block-size: calc(var(--size-border) * 2);
    border-radius: var(--radius-sm) var(--radius-sm) 0 0;
    transition: block-size var(--motion-normal) var(--easing-standard);
  }
  .bar.empty {
    min-block-size: 0;
  }
  .tip {
    position: absolute;
    z-index: 1;
    left: clamp(0px, calc(var(--x) + var(--space-sm)), 100% - var(--w));
    top: clamp(0px, calc(var(--y) - var(--h) - var(--space-sm)), 100% - var(--h));
    width: max-content;
    max-width: 100%;
    display: grid;
    gap: var(--space-xs);
    padding: var(--space-sm) var(--space-md);
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xl);
    box-shadow: var(--glass-shadow), var(--shadow-mid);
    color: var(--color-text);
    white-space: nowrap;
    pointer-events: none;
  }
  .tip-row {
    display: flex;
    align-items: center;
    gap: var(--space-sm);
  }
  .tip-row b {
    margin-inline-start: auto;
    padding-inline-start: var(--space-md);
    font-weight: var(--text-body-bold-weight);
  }
</style>
