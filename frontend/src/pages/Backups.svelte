<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { onMount } from "svelte";
  import ServerBackups, { type BackupActivity } from "./ServerBackups.svelte";
  import Button from "../design/DesignButton.svelte";
  import { api, ApiError } from "../services/api";
  let { t, lang, busy, expired }: { t: (key: string) => string; lang: string; busy: boolean; expired: () => void } = $props();
  type Snapshot = { encrypted_export_enabled: boolean; backup_activity: BackupActivity | null };
  let snapshot = $state<Snapshot | null>(null),
    error = $state(""),
    loading = $state(false);
  async function refresh() {
    loading = true;
    try {
      snapshot = await api<Snapshot>("statistics/overview");
      error = "";
    } catch (e) {
      if (e instanceof ApiError && (e.status === 401 || e.status === 403)) expired();
      else error = "overviewUnavailable";
    } finally {
      loading = false;
    }
  }
  onMount(refresh);
</script>

<div class="stack">
  <div class="row">
    <PageTitle title={t("backups")}/>
    <Button variant="secondary" disabled={loading || busy} onclick={refresh}>{t("refreshMail")}</Button>
  </div>
  {#if error}<p class="error" role="alert">{t(error)}</p>{/if}
  {#if snapshot}
    <ServerBackups exportEnabled={snapshot.encrypted_export_enabled} activity={snapshot.backup_activity} {lang} {t} {busy} {expired}/>
  {:else if loading}
    <!-- The shared loading indicator is shown while the request is pending. -->
  {/if}
</div>
