<script lang="ts">
  import Icon from "../design/DesignIcon.svelte";

  let { name, domainId, large = false }: { name: string; domainId?: number; large?: boolean } = $props();
  let source = $state("");
  let loaded = $state(false);

  $effect(() => {
    const host = name.trim().toLowerCase().replace(/\.$/, "");
    loaded = false;
    source = "";
    if (domainId) {
      source = "/api/domains/" + domainId + "/favicon";
    } else if (host.length <= 253 && /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]*$/.test(host)) {
      const timer = setTimeout(() => source = "/api/domain-favicon/" + encodeURIComponent(host), 600);
      return () => clearTimeout(timer);
    }
  });
</script>

{#if !loaded}<Icon name="domains" {large}/>{/if}
{#if source}
  {#key source}
    <img src={source} alt="" hidden={!loaded} onload={() => loaded = true} onerror={() => loaded = false}/>
  {/key}
{/if}

<style>
  img { width: 100%; height: 100%; object-fit: cover; }
</style>
