<script lang="ts">
  type Item = { value: string; name: string; count?: string };
  let {
    items,
    selected,
    label,
    disabled = false,
    change,
  }: {
    items: Item[];
    selected: string;
    label: string;
    disabled?: boolean;
    change: (value: string) => void;
  } = $props();
</script>

<!-- 목록을 거르는 탭. 하나를 고르면 나머지가 풀린다. 넘치면 가로로 민다. -->
<div class="SegmentTabs" role="group" aria-label={label}>
  {#each items as item (item.value)}
    <button
      type="button"
      aria-pressed={item.value === selected}
      {disabled}
      onclick={() => {
        if (item.value !== selected) change(item.value);
      }}
    >
      <span class="name">{item.name}</span>
      {#if item.count !== undefined}<span class="count">{item.count}</span>{/if}
    </button>
  {/each}
</div>

<style>
  /* 칸마다 흰 유리 알약이고, 고른 칸은 블루베리 색 알약이다. 넘치면 가로로 민다. */
  .SegmentTabs {
    display: flex;
    gap: var(--space-sm);
    min-width: 0;
    max-width: 100%;
    padding: var(--space-xs) 0;
    overflow-x: auto;
    scrollbar-width: none;
  }
  button {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-xs);
    min-height: calc(var(--space-xxl) + var(--space-sm));
    padding: 0 var(--space-lg);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-full);
    background: var(--glass-fill);
    box-shadow: var(--glass-shadow-flat);
    color: var(--color-text-secondary);
    font: inherit;
    white-space: nowrap;
    cursor: pointer;
  }
  @media (hover: hover) {
    button:hover:not(:disabled):not([aria-pressed="true"]) {
      color: var(--color-text);
    }
  }
  button[aria-pressed="true"] {
    background: var(--tint-berry);
    color: var(--color-berry-ink);
    font-weight: var(--text-body-bold-weight);
  }
  button:disabled {
    cursor: wait;
  }
  button:focus-visible {
    outline-offset: var(--size-border);
  }
  @media (max-width: 600px) and (pointer: coarse) {
    button {
      min-height: var(--size-hit-touch);
    }
  }
  .count {
    color: inherit;
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    font-weight: var(--text-body-weight);
  }
</style>
