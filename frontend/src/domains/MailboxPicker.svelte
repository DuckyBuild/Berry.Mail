<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import type { Account, Page } from "../services/domain-directory";
  let {
    page,
    label,
    selected = $bindable(""),
    busy,
    t,
    more,
    extra,
  }: {
    page: Page<Account>;
    label: string;
    selected?: string;
    busy: boolean;
    t: (key: string) => string;
    more: () => void;
    extra?: Account | null;
  } = $props();
  const options = $derived([
    { value: "", name: t("aliasSelect") },
    ...(extra && !page.items.some((a) => a.id === extra.id)
      ? [extra, ...page.items]
      : page.items
    ).map((a) => ({
      value: String(a.id),
      name: a.address + (a.active ? "" : " · " + t("inactive")),
    })),
  ]);
</script>

<div>{label}</div>
<Dropdown
  {options}
  {label}
  {selected}
  change={(value) => (selected = value)}
  disabled={busy || options.length === 1}
/>
{#if page.next !== null}<Button
    variant="secondary"
    disabled={busy}
    onclick={more}>{t("aliasMoreAccounts")}</Button
  >{/if}
{#if options.length === 1}<p>{t("emptyAccounts")}</p>{/if}
