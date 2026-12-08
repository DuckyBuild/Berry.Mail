<script lang="ts">
  import Dropdown from "../design/DesignDropdownButton.svelte";

  import { guides, type Provider } from "./setupGuide";
  let { t, selected = $bindable() }: { t: (key: string) => string; selected: Provider } = $props();
  const options = $derived(Object.keys(guides).map(value => ({
    value, name: t("dnsProvider" + value),
  })));
</script>

<section class="stack" aria-label={t("dnsProvider")}>
  <Dropdown {options} {selected} label={t("dnsProvider")}
    change={(value) => { if (Object.hasOwn(guides, value)) selected = value as Provider; }} />
  <p>{t("dnsGuide" + selected)}</p>
  {#if guides[selected]}
    <a href={guides[selected]} target="_blank" rel="noopener noreferrer">
      {t("dnsProviderDocs")}
    </a>
  {/if}
</section>
