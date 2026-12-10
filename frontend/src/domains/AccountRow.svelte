<script lang="ts">
  import Badge from "../design/DesignBadge.svelte";
  import Button from "../design/DesignButton.svelte";
  import DeletionButton from "./DeletionButton.svelte";
  import ActivationButton from "./ActivationButton.svelte";
  import AccountPasswordReset from "./AccountPasswordReset.svelte";
  import type { Account } from "../services/domain-directory";

  let { account = $bindable(), t, busy, act, refresh, limits, onDisabled }: {
    account: Account;
    t: (key: string) => string;
    busy: boolean;
    refresh: () => Promise<void>;
    act: (fn: () => Promise<void>) => Promise<void>;
    limits: () => void;
    onDisabled?: () => Promise<void>;
  } = $props();
  let editing = $state(false);
</script>

<li class="AccountRow">
  <div class="identity">
    <span class="address" title={account.address}>{account.address}</span>
    {#if !account.active}<Badge tone="danger">{t("inactive")}</Badge>{/if}
  </div>
  <div class="tools" role="group" aria-label={account.address}>
    <ActivationButton scope="accounts" id={account.id} name={account.address} bind:active={account.active} {t} {busy} {act} {onDisabled}/>
    <Button disabled={busy} variant="plain" size="small" iconOnCompact icon="limits" label={t("accountLimits")} onclick={limits}>{t("actionLimits")}</Button>
    {#if account.can_reset_password && !editing}<Button variant="plain" size="small" iconOnCompact icon="admins" label={t("resetAccountPassword")} disabled={busy} onclick={()=>editing=true}>{t("resetAccountPassword")}</Button>{/if}
    {#if account.can_reset_password}<DeletionButton scope="accounts" id={account.id} name={account.address} {busy} {act} {t} {refresh}/>{/if}
  </div>
  {#if account.can_reset_password}<AccountPasswordReset bind:editing {account} {t} {busy} {act}/>{/if}
</li>

<style>
  .AccountRow {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    min-width: 0;
    gap: var(--space-md);
    padding: var(--space-lg) 0;
    border-bottom: var(--size-border) solid var(--color-border);
  }
  .AccountRow:last-child {
    border-bottom: 0;
  }
  .identity {
    min-width: 0;

    display: flex;
    align-items: center;
    gap: var(--space-sm);
  }
  .address {
    min-width: 0;
    font-weight: var(--text-body-bold-weight);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tools {
    display: flex;
    min-width: 0;
    margin-inline-start: auto;
    align-items: center;
    background: var(--color-surface);
    border: var(--size-border) solid var(--color-divider);
    border-radius: var(--radius-lg);
    padding: 0;
    gap: 0;
  }
  @media (max-width: 600px) {
    .AccountRow { column-gap: var(--space-xs); }
    .tools > :global(.DesignButton) { --button-height: var(--button-small-height); }
  }
  .AccountRow > :global(form), .AccountRow > :global(p) { grid-column: 1 / -1; }
  .tools > :global(*) {
    flex: none;
  }
</style>
