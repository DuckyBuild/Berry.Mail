<script module lang="ts">
  export type Usage = {
    quota: string;
    used: string;
    daily_limit: string;
    sent_today: string;
  };
  export type LimitsView = {
    endpoint: string;
    name: string;
    domain: boolean;
    usage: Usage;
  };
</script>

<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { formatUnit } from "../services/format";
  import { untrack } from "svelte";
  import { api } from "../services/api";
  import {
    units,
    parseLimit,
    displayLimit,
    type Unit,
  } from "../services/limits";
  import Button from "../design/DesignButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  let {
    initial,
    usage = $bindable(),
    lang,
    t,
    busy,
    act,
    back,
  }: {
    initial: LimitsView;
    usage: Usage;
    lang: string;
    t: (key: string) => string;
    busy: boolean;
    act: (fn: () => Promise<void>) => Promise<void>;
    back?: () => void;
  } = $props();
  const start = untrack(() => displayLimit(usage.quota));
  let storage = $state(start.value),
    unit = $state<Unit>(start.unit),
    daily = $state(untrack(() => usage.daily_limit)),
    notice = $state("");
  let bytes = $derived(parseLimit(storage, unit)),
    count = $derived(parseLimit(daily));
  async function save() {
    if (bytes === null || count === null) return;
    const delta: { quota?: string; daily_limit?: string } = {};
    if (bytes !== usage.quota) delta.quota = bytes;
    if (count !== usage.daily_limit) delta.daily_limit = count;
    if (!Object.keys(delta).length) return;
    notice = "";
    await api(initial.endpoint, "PUT", delta);
    usage = { ...usage, ...delta };
    notice = "limitsSaved";
    const refreshed = await api<Usage>(initial.endpoint);
    if (refreshed.quota !== usage.quota) {
      const next = displayLimit(refreshed.quota);
      storage = next.value;
      unit = next.unit;
    }
    daily = refreshed.daily_limit;
    usage = refreshed;
  }
</script>

<div class="stack">
  <PageTitle title={t(initial.domain ? "domainLimits" : "accountLimits")}/>
  {#if !initial.domain}<strong>{initial.name}</strong>{/if}
  <div>{t("limitsUsed")} · {formatUnit(BigInt(usage.used), "byte", lang)}</div>
  <div>
    {t("limitsToday")} · {BigInt(usage.sent_today).toLocaleString(lang)}
  </div>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void act(save);
    }}
  >
    <Field label={t("limitsStorage")} bind:value={storage} disabled={busy} />
    <Dropdown
      label={t("limitsUnit")}
      options={Object.keys(units).map((value) => ({ value, name: value }))}
      selected={unit}
      change={(v) => (unit = v as Unit)}
      disabled={busy}
    />
    <Field label={t("limitsDaily")} bind:value={daily} disabled={busy} />
    <div>{t("limitsHelp")}</div>
    {#if bytes === null || count === null}<div role="alert">
        {t("limitsInvalid")}
      </div>{/if}
    <div class="actions">
      <Button
        type="submit"
        disabled={busy ||
          bytes === null ||
          count === null ||
          (bytes === usage.quota && count === usage.daily_limit)}
        >{t("limitsSave")}</Button
      >
      {#if back}<Button variant="plain" disabled={busy} onclick={back}>{t("back")}</Button
      >{/if}
    </div>
  </form>
  {#if notice}<div role="status">{t(notice)}</div>{/if}
</div>
