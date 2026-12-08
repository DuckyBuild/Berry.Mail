<script lang="ts">
  import { untrack } from "svelte";
  import Button from "../design/DesignButton.svelte";
  import MailboxPicker from "./MailboxPicker.svelte";
  import { api } from "../services/api";
  import type { Account, Domain, Page } from "../services/domain-directory";
  let {
    domain,
    initial,
    accounts,
    t,
    busy,
    act,
    more,
  }: {
    domain: Domain;
    initial: Account | null;
    accounts: Page<Account>;
    t: (key: string) => string;
    busy: boolean;
    act: (fn: () => Promise<void>) => Promise<void>;
    more: () => void;
  } = $props();
  let saved = $state<Account | null>(untrack(() => initial));
  let selected = $state(untrack(() => (initial ? String(initial.id) : "")));
  const choice = $derived(
    accounts.items.find((a) => String(a.id) === selected) ??
      (String(saved?.id) === selected ? saved : null),
  );
  async function save(next: Account | null) {
    const endpoint = "domains/" + domain.id + "/catch-all";
    if (next) await api(endpoint, "PUT", { account: next.id });
    else await api(endpoint, "DELETE");
    saved = next;
    selected = next ? String(next.id) : "";
  }
</script>

<section class="stack" aria-label={t("catchTitle")}>
  <h2>{t("catchTitle")}</h2>
  <div>{t("catchHelp")}</div>
  <div role="status">
    {#if saved}{t("catchCurrent")} · {saved.address}{#if !saved.active}
        · {t("inactive")}{/if}{:else}{t("catchOff")}{/if}
  </div>
  <MailboxPicker
    page={accounts}
    extra={saved}
    label={t("catchTarget")}
    bind:selected
    {t}
    {busy}
    {more}
  />
  <div class="actions">
    <Button
      variant="secondary"
      disabled={busy || !choice || !choice.active || choice.id === saved?.id}
      onclick={() => act(() => save(choice))}>{t("catchSave")}</Button
    >
    {#if saved}<Button
        variant="plain"
        disabled={busy}
        onclick={() => act(() => save(null))}>{t("catchDisable")}</Button
      >{/if}
  </div>
</section>
