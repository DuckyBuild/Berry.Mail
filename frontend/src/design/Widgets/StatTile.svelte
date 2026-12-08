<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();
</script>

<div class="StatTile">
  <dt>{label}</dt>
  <dd>{value}</dd>
</div>

<style>
  .StatTile {
    display: grid;
    align-content: space-between;
    gap: var(--space-md);
    min-width: 0;
    padding: var(--space-lg) var(--space-xl);
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xxl);
    box-shadow: var(--glass-shadow);
  }
  dt {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  dd {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;

    font-size: var(--text-display-size);
    line-height: var(--text-display-line);
    font-weight: var(--text-display-weight);
    font-variant-numeric: tabular-nums;
  }
  @media (max-width: 600px) {
    .StatTile {
      gap: var(--space-xs);
      padding: var(--space-md) var(--space-lg);
    }
    dd {
      font-size: var(--text-headline-size);
      line-height: var(--text-headline-line);
      font-weight: var(--text-headline-weight);
    }
  }
</style>
