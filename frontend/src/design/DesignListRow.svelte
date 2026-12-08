<script lang="ts">
  import type { Snippet } from "svelte";
  let {
    children,
    selected = false,
    disabled = false,
    onclick,
  }: {
    children: Snippet;
    selected?: boolean;
    disabled?: boolean;
    onclick: () => void;
  } = $props();
</script>

<button type="button" {disabled} aria-current={selected || undefined} {onclick}
  >{@render children()}</button
>

<style>
  button {
    display: block;
    width: 100%;
    min-height: var(--size-hit-touch);
    text-align: start;
    font: inherit;
    color: var(--color-text);
    background: transparent;
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-lg);
    padding: var(--space-sm) var(--space-md);
    overflow-wrap: anywhere;
    cursor: pointer;
  }
  button[aria-current="true"] {
    background: var(--tint-berry);
    color: var(--color-berry-ink);
    font-weight: var(--text-title-weight);
  }
  button:hover:not(:disabled):not([aria-current="true"]) {
    background: var(--color-glass-row);
  }
  button:active:not(:disabled) {
    text-decoration: underline;
  }
  button:disabled {
    cursor: wait;
  }
</style>
