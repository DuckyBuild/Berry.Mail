<script lang="ts" generics="T">
  import { onMount, type Snippet } from "svelte";
  import { getSectionLoader } from "./section-loader";
  import { ApiError } from "../services/api";
  import Card from "../design/DesignCard.svelte";
  import Button from "../design/DesignButton.svelte";
  let { id, load, children, t, framed = true }: {
    framed?: boolean;
    id: string; load: () => Promise<T>; children: Snippet<[T, () => void]>;
    t: (key: string) => string;
  } = $props();
  const schedule = getSectionLoader();
  let mounted = false;
  let request = $state<Promise<T | undefined>>();
  function refresh() { request = schedule(async () => mounted ? await load() : undefined); }
  onMount(() => {
    mounted = true;
    refresh();
    return () => { mounted = false; };
  });
</script>

<div id={"domain-" + id}>
  {#snippet content()}
    {#await request}
      <p role="status" class="loading-message">{t("loading")}</p>
    {:then data}
      {#if data !== undefined}{@render children(data, refresh)}{/if}
    {:catch error}
      <p role="alert">{t(error instanceof ApiError ? error.code : "network")}</p>
      <Button variant="secondary" onclick={refresh}>{t("retry")}</Button>
    {/await}
  {/snippet}
  {#if framed}<Card>{@render content()}</Card>{:else}{@render content()}{/if}
</div>
