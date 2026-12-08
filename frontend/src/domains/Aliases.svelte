<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { untrack } from "svelte";
  import { api, ApiError } from "../services/api";
  import {
    readAccounts,
    readAliases,
    type Domain,
    type Page,
    type Account,
    type Alias,
  } from "../services/domain-directory";
  import Button from "../design/DesignButton.svelte";
  import MailboxPicker from "./MailboxPicker.svelte";
  import CatchAll from "./CatchAll.svelte";
  import Field from "../design/DesignTextField.svelte";
  let {
    domain,
    initial,
    busy,
    t,
    act,
    back,
  }: {
    domain: Domain;
    initial: {
      aliases: Page<Alias, string>;
      accounts: Page<Account>;
      catchAll: Account | null;
    };
    busy: boolean;
    t: (key: string) => string;
    act: (fn: () => Promise<void>) => Promise<void>;
    back?: () => void;
  } = $props();
  let aliases = $state(untrack(() => initial.aliases)),
    accounts = $state(untrack(() => initial.accounts));
  let local = $state(""),
    target = $state(""),
    notice = $state("");
  async function moreAliases() {
    const page = await readAliases(domain.id, aliases.next);
    aliases = { items: [...aliases.items, ...page.items], next: page.next };
  }
  async function moreAccounts() {
    const page = await readAccounts(domain.id, accounts.next);
    accounts = { items: [...accounts.items, ...page.items], next: page.next };
  }
  async function add() {
    notice = "";
    await api("domains/" + domain.id + "/aliases", "POST", {
      local: local.trim(),
      account: Number(target),
    });
    notice = "aliasAdded";
    local = "";
    aliases = await readAliases(domain.id);
  }
  async function remove(alias: Alias) {
    if (
      !window.confirm(
        t("aliasConfirm").replace("{address}", () => alias.address),
      )
    )
      return;
    notice = "";
    try {
      await api(
        "domains/" + domain.id + "/aliases/" + encodeURIComponent(alias.local),
        "DELETE",
      );
    } catch (e) {
      if (!(e instanceof ApiError && e.status === 404)) throw e;
    }
    aliases = {
      ...aliases,
      items: aliases.items.filter((a) => a.local !== alias.local),
    };
    notice = "aliasRemoved";
  }
</script>

<div class="stack">
  <PageTitle icon="aliases" title={t("aliases")}/>
  <strong>{domain.name}</strong>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      if (!busy && local.trim() && target) void act(add);
    }}
  >
    <Field label={t("aliasLocal")} bind:value={local} disabled={busy}>
      {#snippet suffix()}<span>@{domain.name}</span>{/snippet}
    </Field>
    <MailboxPicker
      page={accounts}
      label={t("aliasTarget")}
      bind:selected={target}
      {busy}
      {t}
      more={() => act(moreAccounts)}
    />
    <Button type="submit" disabled={busy || !local.trim() || !target}
      >{t("aliasAdd")}</Button
    >
  </form>
  {#if notice}<div role="status">{t(notice)}</div>{/if}
  {#if !aliases.items.length && aliases.next === null}<p>
      {t("aliasEmpty")}
    </p>{/if}
  {#each aliases.items as alias (alias.local)}
    <div class="row">
      <div>
        <strong>{alias.address}</strong>
        <div>{t("aliasTarget")} · {alias.target}</div>
      </div>
      <Button
        variant="secondary"
        disabled={busy}
        onclick={() => act(() => remove(alias))}>{t("aliasRemove")}</Button
      >
    </div>
  {/each}
  <div class="actions">
    {#if aliases.next !== null}<Button
        disabled={busy}
        variant="secondary"
        onclick={() => act(moreAliases)}>{t("loadMore")}</Button
      >{/if}
  </div>
  <CatchAll
    {domain}
    {accounts}
    initial={initial.catchAll}
    {t}
    {busy}
    {act}
    more={() => act(moreAccounts)}
  />
  <div class="actions">
    {#if back}<Button disabled={busy} variant="plain" onclick={back}
      >{t("back")}</Button
    >{/if}
  </div>
</div>

<style>
  .row {
    overflow-wrap: anywhere;
  }
</style>
