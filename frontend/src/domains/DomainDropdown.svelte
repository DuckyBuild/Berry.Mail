<script lang="ts">
  import type {ComponentProps} from "svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import DomainFavicon from "./DomainFavicon.svelte";
  let props: Omit<ComponentProps<typeof Dropdown>,"optionIcon"> = $props();
</script>

<Dropdown {...props}>
  {#snippet optionIcon(option)}
    <span class="mark" aria-hidden="true"><DomainFavicon domainId={Number(option.value)} name={option.value ? option.name : ""}/></span>
  {/snippet}
</Dropdown>

<style>
  .mark{display:inline-grid;place-items:center;flex:none;width:var(--size-icon);height:var(--size-icon);overflow:hidden}
</style>
