<script lang="ts">
  import Password from "../DesignPasswordField.svelte";
  let { t, busy, replacement = $bindable(), confirmation = $bindable() }: {
    t: (key: string) => string;
    busy: boolean;
    replacement: string;
    confirmation: string;
  } = $props();
</script>

<Password label={t("securityNew")} show={t("showPassword")} hide={t("hidePassword")} hint={t("passwordHint")}
  autocomplete="new-password" bind:value={replacement} disabled={busy} />
<Password label={t("securityRepeat")} show={t("showPassword")} hide={t("hidePassword")}
  autocomplete="new-password" bind:value={confirmation} disabled={busy} />
