<script module lang="ts">
  export type BackupActivity = {
    last_completed_at: number | null;
  } & ({state:"starting"|"disabled"|"waiting"|"running"} | {state:"failed"|"schedule_unavailable"; retry_at:number});
</script>

<script lang="ts">
  import Button from "../design/DesignButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Card from "../design/DesignCard.svelte";
  import { api, ApiError, type Page } from "../services/api";
  let { t, lang, activity, busy, expired, exportEnabled }: { exportEnabled:boolean; lang:string; activity:BackupActivity|null; t: (key: string) => string; busy: boolean; expired: () => void } = $props();
  let backups = $state<Page<string, string> | null>(null);
  let listing = $state(false);
  let verifying = $state(""), verified = $state("");
  type Schedule = {minute_utc:number; retention_days:number|null};
  let policy = $state<{schedule:Schedule|null; managed_by_cli:boolean; recipient?:string}|null>(null);
  let at = $state(""), days = $state(""), scheduling = $state(false), scheduleSaved = $state(false);
  const validSchedule = $derived((at === "" && days === "") || (/^(?:[01]\d|2[0-3]):[0-5]\d$/.test(at)
    && (days === "" || (/^[1-9]\d*$/.test(days) && Number(days) <= 4294967295))));
  async function loadSchedule() {
    scheduling = true;
    backupError = "";
    try {
      policy = await api<{schedule:Schedule|null; managed_by_cli:boolean; recipient?:string}>("backups/schedule");
      const minutes = policy.schedule?.minute_utc;
      at = minutes === undefined ? "" : [Math.floor(minutes/60), minutes%60].map(n=>String(n).padStart(2,"0")).join(":");
      days = String(policy.schedule?.retention_days ?? "");
      scheduleSaved = false;
    } catch (e) { reportError(e); }
    finally { scheduling = false; }
  }
  async function saveSchedule() {
    if (working || !validSchedule || !policy || policy.managed_by_cli) return;
    scheduling = true;
    backupError = "";
    scheduleSaved = false;
    try {
      const [hour, minute] = at.split(":").map(Number);
      const schedule = at ? {minute_utc:hour*60+minute, retention_days:days ? Number(days) : null} : null;
      await api("backups/schedule","PUT",schedule);
      policy = {...policy, schedule};
      scheduleSaved = true;
    } catch (e) { reportError(e); }
    finally { scheduling = false; }
  }
  async function verifyBackup(name: string) {
    if (verifying) return;
    verifying = name;
    verified = "";
    backupError = "";
    try {
      await api("backups/" + encodeURIComponent(name) + "/verify", "POST");
      verified = name;
    } catch (e) {
      reportError(e);
    } finally {
      verifying = "";
    }
  }
  function reportError(error: unknown) {
    if (error instanceof ApiError && (error.status === 401 || error.status === 403)) expired();
    else backupError = error instanceof ApiError ? error.code : "network";
  }
  async function loadBackups(after = "") {
    if (listing) return;
    listing = true;
    verified = "";
    backupError = "";
    try {
      backups = await api<Page<string, string>>("backups?limit=25&after=" + encodeURIComponent(after));
    } catch (e) {
      reportError(e);
    } finally {
      listing = false;
    }
  }
  let exportTarget = $state("");
  const selection = $derived(exportTarget.trim());
  let backupId = "";
  let savingBackup = $state(false), backupPath = $state(""), backupError = $state("");
  let restoring = $state(""), restored = $state("");
  const working = $derived(busy || scheduling || savingBackup || listing || !!verifying || !!restoring);
  async function restoreBackup(name: string) {
    if (working) return;
    restoring = name;
    restored = "";
    backupError = "";
    try {
      await api("backups/" + encodeURIComponent(name) + "/restore", "POST");
      restored = "restores/" + name;
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) backupError = "backupRestoreExists";
      else reportError(e);
    } finally {
      restoring = "";
    }
  }
  async function createBackup() {
    if (savingBackup) return;
    savingBackup = true;
    backupPath = "";
    backupError = "";
    try {
      backupId ||= crypto.randomUUID();
      await api("backups/" + backupId, "PUT");
      backupPath = "backups/manual-" + backupId;
      backupId = "";
      if (backups) await loadBackups();
    } catch (e) {
      reportError(e);
    } finally {
      savingBackup = false;
    }
  }
</script>

<Card icon="backups" title={t("serverBackup")} subtitle={t("eyebrowBackup")}>
  {#if activity}
    <p class:error={activity.state === "failed" || activity.state === "schedule_unavailable"}>{t("dailyBackupState_" + activity.state)}
      {#if "retry_at" in activity}
        <time datetime={new Date(activity.retry_at * 1000).toISOString()}>{new Date(activity.retry_at * 1000).toLocaleString(lang)}</time>
      {/if}
    </p>
    {#if activity.last_completed_at !== null}
      <p>{t("dailyBackupLastCompleted")} <time datetime={new Date(activity.last_completed_at * 1000).toISOString()}>{new Date(activity.last_completed_at * 1000).toLocaleString(lang)}</time></p>
    {/if}
  {/if}
  <div class="actions">
    <Button variant="secondary" disabled={working} onclick={createBackup}>{t("createServerBackup")}</Button>
    <Button variant="secondary" disabled={working} onclick={() => loadBackups()}>{t("listBackups")}</Button>
  </div>
  {#if exportEnabled}
    <a href="/api/backups/download">{t("downloadEncryptedBackup")}</a>
    <Field label={t("backupSelection")} bind:value={exportTarget} required={false}/>
    {#if selection}
      <a href={"/api/backups/download?" + new URLSearchParams(selection.includes("@") ? {account: selection} : {domain: selection}).toString()}>{t("downloadSelectedBackup")}</a>
    {/if}
  {/if}
  <Button variant="secondary" disabled={working} onclick={loadSchedule}>{t("dailyBackupSchedule")}</Button>
  {#if policy}
    <form class="stack" onsubmit={e=>{e.preventDefault(); void saveSchedule();}} oninput={()=>scheduleSaved=false}>
      <Field label={t("dailyBackupTime")} type="time" required={false} bind:value={at} disabled={working || policy.managed_by_cli}/>
      <Field label={t("dailyBackupRetention")} inputmode="numeric" required={false} bind:value={days} disabled={working || policy.managed_by_cli}/>
      <p>{t("dailyBackupHelp")}</p>
      {#if policy.recipient}<p>{t("scheduledRecoveryKey")} <code>{policy.recipient}</code></p>{/if}
      {#if policy.managed_by_cli}<p>{t("backupScheduleCli")}</p>
      {:else}<Button type="submit" disabled={working || !validSchedule}>{t("saveBackupSchedule")}</Button>{/if}
      {#if scheduleSaved}<p role="status">{t("backupScheduleSaved")}</p>{/if}
    </form>
  {/if}
  {#if savingBackup}<p role="status">{t("creatingServerBackup")}</p>{/if}
  {#if backupPath}<p role="status">{t("backupSaved")} <code>{backupPath}</code></p>{/if}
  {#if listing}<p role="status" class="loading-message">{t("loading")}</p>{/if}
  {#if backups}
    {#if backups.items.length}
      <ul class="backups">{#each backups.items as name}
        <li><code>backups/{name}</code>
          <span class="tools">
            <Button variant="plain" disabled={working} onclick={() => verifyBackup(name)}>{t("verifyBackup")}</Button>
            <Button variant="plain" disabled={working} onclick={() => restoreBackup(name)}>{t("restoreBackup")}</Button>
          </span>
          {#if restoring === name}<span role="status">{t("restoringBackup")}</span>{/if}
          {#if verifying === name}<span role="status">{t("checkingBackup")}</span>{/if}
          {#if verified === name}<span class="ok" role="status">{t("verifiedBackup")}</span>{/if}
        </li>
      {/each}</ul>
    {:else}<p>{t("noBackups")}</p>{/if}
    {#if backups.next}<Button variant="secondary" disabled={working} onclick={() => loadBackups(backups?.next ?? "")}>{t("queueNext")}</Button>{/if}
  {/if}
  {#if restored}<p role="status">{t("backupRestored")} <code>{restored}</code></p>{/if}
  {#if backupError}<p class="error" role="alert">{t(backupError)}</p>{/if}
</Card>

<style>
  p {
    margin: 0;
    font-size: var(--text-body-size);
  }
  code {
    overflow-wrap: anywhere;
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    color: var(--color-text);
  }
  .backups {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .backups li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-xs) var(--space-sm);
    padding-block: var(--space-sm);
    border-bottom: var(--size-border) solid var(--color-border);
  }
  .backups li:last-child {
    border-bottom: 0;
  }
  .ok {
    color: var(--color-success);
    font-size: var(--text-body-size);
    font-weight: var(--text-body-bold-weight);
  }
  .ok::before {
    content: "✓ ";
  }
  .tools {
    display: flex;
    gap: var(--space-xs);
  }
</style>
