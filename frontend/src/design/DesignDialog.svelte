<script lang="ts">
  import "./wizard-dialog.css";
  import type { Snippet } from "svelte";
  import Button from "./DesignButton.svelte";

  let { label, doneLabel, children }: { label: string; doneLabel: string; children: Snippet } = $props();
  let dialog: HTMLDialogElement;
  let visible = $state(false);

  export function open() {
    dialog.showModal();
    visible = true;
  }
</script>

<dialog class="wizard-dialog" bind:this={dialog} aria-label={label} onclose={() => visible = false}>
  {#if visible}<div class="dialog-body">{@render children()}</div>{/if}
  <footer><Button size="small" onclick={() => dialog.close()}>{doneLabel}</Button></footer>
</dialog>
