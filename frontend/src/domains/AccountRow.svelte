<script lang="ts">
  import Icon from "../design/DesignIcon.svelte";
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
</script>

<li class="AccountRow">
  <div class="identity">
    <span class="mail-icon"><Icon name="mailbox"/></span>
    <span class="address">{account.address}</span>
    {#if !account.active}<Badge tone="danger">{t("inactive")}</Badge>{/if}
  </div>
  <div class="tools">
    <ActivationButton scope="accounts" id={account.id} name={account.address} bind:active={account.active} {t} {busy} {act} {onDisabled}/>
    <Button disabled={busy} variant="secondary" onclick={limits}>{t("accountLimits")}</Button>
    {#if account.can_reset_password}<AccountPasswordReset {account} {t} {busy} {act}/>{/if}
    {#if account.can_reset_password}<DeletionButton scope="accounts" id={account.id} name={account.address} {busy} {act} {t} {refresh}/>{/if}
  </div>
</li>

<style>
  .AccountRow {
    display: grid;
    gap: var(--space-md);
    padding: var(--space-lg) 0;
    border-bottom: var(--size-border) solid var(--color-border);
  }
  .AccountRow:last-child {
    border-bottom: 0;
  }
  .identity {
    display: flex;
    align-items: center;
    gap: var(--space-sm);
  }
  .mail-icon {
    display: grid;
    place-items: center;
    flex: none;
    padding: var(--space-sm);
    border-radius: var(--radius-md);
    background: var(--color-surface);
    color: var(--color-primary);
  }
  .address {
    min-width: 0;
    font-weight: var(--text-body-bold-weight);
    overflow-wrap: anywhere;
  }
  .tools {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, calc(var(--space-xl) * 5)), 1fr));
    align-items: start;
    gap: var(--space-sm);
  }
  .tools :global(form) {
    grid-column: 1 / -1;
  }
</style>
