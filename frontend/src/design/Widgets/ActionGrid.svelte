<script lang="ts">
  import Icon, { type IconName } from "../DesignIcon.svelte";
  let {
    items,
    disabled = false,
    select,
  }: {
    items: { id: string; text: string; icon: IconName }[];
    disabled?: boolean;
    select: (id: string) => void;
  } = $props();
</script>

<ul class="ActionGrid">
  {#each items as item (item.id)}
    <li>
      <button type="button" {disabled} onclick={() => select(item.id)}>
        <span class="icon"><Icon name={item.icon} /></span>
        <span class="text">{item.text}</span>
        <span class="go"><Icon name="chevronRight" /></span>
      </button>
    </li>
  {/each}
</ul>

<style>
  .ActionGrid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, calc(var(--space-xxxl) * 4)), 1fr));
    gap: var(--space-sm);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    padding: 0;
  }
  button {
    display: flex;
    align-items: center;
    gap: var(--space-md);
    min-height: var(--size-hit-touch);
    padding: var(--space-xs) var(--space-md);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-lg);
    background: var(--glass-fill);
    box-shadow: var(--glass-shadow-flat);
    color: var(--color-text);
    font: inherit;
    text-align: start;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--easing-standard), border-color var(--motion-fast) var(--easing-standard);
  }
  button:hover:not(:disabled) {
    background: var(--tint-berry);
  }
  button:disabled {
    opacity: var(--state-disabled);
    cursor: wait;
  }
  .icon {
    display: grid;
    flex: none;
    place-items: center;
    width: var(--size-control);
    height: var(--size-control);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-md);
    background: var(--tint-berry);
    color: var(--color-berry-ink);
  }
  .text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .go {
    display: inline-flex;
    color: var(--color-text-secondary);
  }
  @media (prefers-reduced-motion: reduce) {
    button {
      transition: none;
    }
  }
</style>
