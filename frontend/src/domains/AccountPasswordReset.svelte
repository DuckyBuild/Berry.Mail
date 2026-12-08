<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import NewPasswordFields from "../design/Widgets/NewPasswordFields.svelte";
  import { api, ApiError } from "../services/api";
  import type { Account } from "../services/domain-directory";

  let { account, t, busy, act }: {
    account: Account;
    t: (key: string) => string;
    busy: boolean;
    act: (fn: () => Promise<void>) => Promise<void>;
  } = $props();
  let editing = $state(false), saved = $state(false);
  let replacement = $state(""), confirmation = $state("");

  function close() {
    replacement = confirmation = "";
    editing = false;
  }
  async function reset() {
    if (!replacement || replacement !== confirmation)
      throw new ApiError("securityMismatch", 400);
    await api("accounts/" + account.id + "/password", "PUT", {new_password: replacement});
    close();
    saved = true;
  }
</script>

{#if editing}
  <form onsubmit={(e) => {e.preventDefault(); void act(reset);}}>
    <p>{t("resetAccountHelp").replace("{address}", () => account.address)}</p>
    <NewPasswordFields {t} {busy} bind:replacement bind:confirmation />
    <div class="actions">
      <Button type="submit" disabled={busy || !replacement || !confirmation}>{t("resetAccountPassword")}</Button>
      <Button variant="plain" disabled={busy} onclick={close}>{t("back")}</Button>
    </div>
  </form>
{:else}
  <Button variant="secondary" disabled={busy} onclick={() => { saved = false; editing = true; }}>{t("resetAccountPassword")}</Button>
  {#if saved}<p role="status">{t("resetAccountSaved").replace("{address}", () => account.address)}</p>{/if}
{/if}
