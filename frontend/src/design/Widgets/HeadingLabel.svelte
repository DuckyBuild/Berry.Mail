<script lang="ts">
  import DesignIcon, { type IconName } from "../DesignIcon.svelte";
  let { icon, text }: { icon: IconName; text: string } = $props();
</script>

<span class="heading-label"><DesignIcon name={icon}/><span class="text">{text}</span></span>

<style>
  .heading-label { display: flex; align-items: center; gap: var(--space-sm); min-width: 0; }
  .text { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
</style>
