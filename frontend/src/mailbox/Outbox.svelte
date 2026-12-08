<script lang="ts">
  import { onMount } from "svelte";
  import Button from "../design/DesignButton.svelte";
  import { api, ApiError, type Page } from "../services/api";

  let { domain, lang, t }: { domain: string; lang: string; t: (key:string)=>string } = $props();
  type Delivery = { id:number; sender:string; recipient:string; created:number; state:"pending"|"sending" };
  let page = $state<Page<Delivery>>({items:[], next:null});
  let cursors = $state([0]), busy = $state(true), error = $state("");

  async function load(history: number[]) {
    busy = true;
    error = "";
    try {
      const query = new URLSearchParams({state:"active", limit:"10", after:String(history[history.length-1])});
      if (domain) query.set("domain", domain);
      page = await api<Page<Delivery>>("queue?" + query);
      cursors = history;
    } catch (e) {
      error = e instanceof ApiError ? e.code : "network";
    } finally { busy = false; }
  }
  onMount(() => { void load([0]); });
</script>

<div class="refresh"><Button variant="plain" icon="refresh" label={t("refreshMail")} disabled={busy} onclick={()=>load([0])}/></div>
{#if error}<p role="alert">{t(error)}</p>
{:else if busy}<!-- The shared loading indicator is shown while the request is pending. -->
{:else if !page.items.length}<p class="folder-empty">{t("emptyFolder")}</p>
{:else}
  <ul>
    {#each page.items as entry (entry.id)}
      <li><span>{entry.sender} → <strong>{entry.recipient}</strong></span>
        <span class="meta">{t("queueShort_"+entry.state)}<br/>{new Date(entry.created*1000).toLocaleString(lang)}</span></li>
    {/each}
  </ul>
{/if}
{#if cursors.length > 1 || page.next !== null}
  <div class="pages">
    <Button size="small" variant="secondary" icon="chevronLeft" label={t("queuePrevious")} disabled={busy || cursors.length===1} onclick={()=>load(cursors.slice(0,-1))}/>
    <span>{cursors.length.toLocaleString(lang)}</span>
    <Button size="small" variant="secondary" icon="chevronRight" label={t("queueNext")} disabled={busy || page.next===null} onclick={()=>load([...cursors,page.next!])}/>
  </div>
{/if}

<style>
  .refresh { justify-self: end; }
  ul { list-style: none; padding: 0; margin: 0; }
  li, .pages { display: flex; align-items: center; gap: var(--space-sm); }
  li { justify-content: space-between; padding: var(--space-sm); }
  li + li { border-top: var(--size-border) solid var(--color-divider); }
  .meta { text-align: end; color: var(--color-text-secondary); font-size: var(--text-caption-size); }
  .pages { justify-content: center; }
</style>
