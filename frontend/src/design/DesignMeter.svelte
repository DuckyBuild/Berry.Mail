<script lang="ts">
  let { value, max = 1 }: { value: number; max?: number } = $props();
  const ratio = $derived(max > 0 ? Math.min(1, Math.max(0, value / max)) : 0);
</script>

<span class="DesignMeter" aria-hidden="true"
  ><span class="fill" style:inline-size={ratio * 100 + "%"}></span></span
>

<style>
  .DesignMeter {
    display: block;
    block-size: var(--space-sm);
    border-radius: var(--radius-full);
    background: var(--color-border);
    overflow: hidden;
  }
  .fill {
    display: block;
    block-size: 100%;
    border-radius: var(--radius-full);
    background: var(--color-primary);
    transition: inline-size var(--motion-normal) var(--easing-standard);
  }
</style>
