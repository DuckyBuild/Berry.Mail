<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import { copyText } from "../services/clipboard";
  import { api } from "../services/api";

  let {scope, id, name, accountCount = 0, membership, t, busy, act, refresh}: {
    scope: "accounts" | "domains"; id: number; name: string; accountCount?: number; membership?: string;
    t: (key: string) => string; busy: boolean;
    act: (fn: () => Promise<void>) => Promise<void>; refresh: () => Promise<void>;
  } = $props();

  import Field from "../design/DesignTextField.svelte";

  let dialog = $state<HTMLDialogElement>();
  let confirmation = $state("");
  let copyNotice = $state("");
  const instruction = $derived(t("removalConfirmation").split("{name}"));
  const titleId = $props.id();

  async function removeAccount() {
    const path = "accounts/" + id;
    const preview = await api<{messages: number; drafts: number; outstanding_deliveries: number}>(path + "/deletion-preview");
    const impact = t("accountRemovalImpact").replace("{messages}", String(preview.messages))
      .replace("{drafts}", String(preview.drafts)).replace("{jobs}", String(preview.outstanding_deliveries));
    const address = window.prompt(impact + "\n\n" + t("removalConfirmation").replace("{name}", () => name));
    if (address !== name) return;
    await api(path, "DELETE", {address});
    await refresh();
  }
  function open() {
    if (scope === "accounts") { void act(removeAccount); return; }
    confirmation = "";
    copyNotice = "";
    dialog?.showModal();
  }
  function confirmDomain() {
    if (busy || confirmation !== name) return;
    dialog?.close();
    void act(async () => {
      await api("domains/" + id, "DELETE", {name: confirmation, membership});
      await refresh();
    });
  }
</script>

{#if scope === "accounts"}
  <Button variant="plain" size="small" iconOnCompact destructive icon="trash" label={t("removeMailAccount")} disabled={busy} onclick={open}>{t("actionDelete")}</Button>
{:else}
  <Button variant="danger" disabled={busy} onclick={open}>{t("removeMailDomain")}</Button>
  <dialog bind:this={dialog} aria-labelledby={titleId}>
    <form onsubmit={event=>{event.preventDefault();confirmDomain();}}>
      <header><h2 id={titleId}>{t("removeMailDomain")}</h2>
        <Button size="small" variant="plain" onclick={()=>dialog?.close()}>{t("closeMenu")}</Button>
      </header>
      <div class="content">
        <strong>{name}</strong>
        <p>{t("domainRemovalImpact").replace("{count}",String(accountCount))}</p>
        <Field label={t("domainName")} bind:value={confirmation}>
          {#snippet hint()}
            {instruction[0]}<span class="copy-name" class:copied={copyNotice === "dnsCopied"}>{name}<Button variant="plain" size="small" icon={copyNotice === "dnsCopied" ? "check" : "copy"} label={t(copyNotice === "dnsCopied" ? "dnsCopied" : "copyMail") + " · " + name} onclick={async()=>{copyNotice=await copyText(name)}}/></span>{instruction[1]}
          {/snippet}
        </Field>
        {#if copyNotice === "dnsCopyFailed"}<span role="status">{t(copyNotice)}</span>{/if}
      </div>
      <footer>
        <Button size="small" variant="secondary" onclick={()=>dialog?.close()}>{t("cancelEdit")}</Button>
        <Button type="submit" size="small" variant="danger" disabled={busy || confirmation !== name}>{t("removeMailDomain")}</Button>
      </footer>
    </form>
  </dialog>
{/if}
<style>
  dialog{padding:0;width:min(calc(100% - var(--space-xl)),calc(var(--space-xxxl)*10));max-height:calc(100dvh - var(--space-xl));border:var(--size-border) solid var(--color-border);border-radius:var(--radius-lg);color:var(--color-text);background:var(--color-surface-raised);box-shadow:var(--shadow-mid)}
  dialog::backdrop{background:var(--color-text);opacity:.4}
  form{gap:0}
  header,footer{display:flex;align-items:center;gap:var(--space-sm);padding:var(--space-md) var(--space-xl)}
  header{position:sticky;top:0;z-index:1;justify-content:space-between;background:var(--color-surface);border-bottom:var(--size-border) solid var(--color-divider)}
  .copy-name { overflow-wrap: anywhere; }
  .copy-name.copied :global(button) { color: var(--color-success); }
  .copy-name :global(button) {
    margin-inline-start: var(--space-xs);
    vertical-align: middle;
  }
  h2,p{margin:0}
  .content{display:grid;gap:var(--space-md);padding:var(--space-xl)}
  footer{justify-content:flex-end;border-top:var(--size-border) solid var(--color-divider)}
</style>
