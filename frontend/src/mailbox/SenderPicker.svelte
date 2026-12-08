<script lang="ts">
  import {onMount} from "svelte";
  import Button from "../design/DesignButton.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import {api, type Page} from "../services/api";

  let {value = $bindable<string | undefined>(), disabled, t}: {
    value?: string; disabled: boolean; t: (key:string)=>string;
  } = $props();
  let primary = $state(""), aliases = $state<string[]>([]), next = $state<string|null>(null);
  let loading = $state(false), failed = $state(false);
  const options = $derived([
    {value:"", name:primary},
    ...Array.from(new Set(value ? [value,...aliases] : aliases)).map(address=>({value:address,name:address})),
  ]);
  async function load() {
    if (loading) return;
    loading = true;
    failed = false;
    try {
      const params = new URLSearchParams({limit:"50", after:next ?? ""});
      const page = await api<{primary:string; aliases:Page<string,string>}>("mail/senders?" + params);
      primary = page.primary;
      aliases = [...aliases,...page.aliases.items];
      next = page.aliases.next;
    } catch {
      failed = true;
    } finally {
      loading = false;
    }
  }
  onMount(()=>{void load()});
</script>
<div class="stack">
  {#if primary}
    <Dropdown label={t("fromMail")} selected={value ?? ""} {options} change={address=>value=address} {disabled}/>
  {/if}
  {#if failed}<p role="alert">{t("sendersUnavailable")}</p>{/if}
  {#if next || failed}
    <Button variant="secondary" disabled={disabled || loading} onclick={load}>{t(failed ? "retry" : "loadMore")}</Button>
  {/if}
</div>
