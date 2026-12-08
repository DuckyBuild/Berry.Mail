<script lang="ts">
  import Field from "../design/DesignTextField.svelte";
  import DomainFavicon from "./DomainFavicon.svelte";

  let { value = $bindable(""), label, disabled = false }: { value?: string; label: string; disabled?: boolean } = $props();
</script>

<Field {label} {disabled} bind:value>
  {#snippet prefix()}<span class="preview"><DomainFavicon name={value}/></span>{/snippet}
</Field>

<style>
  .preview {
    display: grid;
    place-items: center;
    overflow: hidden;
    flex: none;
    width: var(--space-xxl);
    height: var(--space-xxl);
    border-radius: var(--radius-md);
    color: var(--color-brand-accent);
  }
</style>
