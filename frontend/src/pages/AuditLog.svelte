<script module lang="ts">
  import {api,type Page} from "../services/api";
  import type {AuditEvent} from "../design/Widgets/AuditEvents.svelte";
  export type AuditPage = Page<AuditEvent>;
  export function readAudit(after = 0, action = "") {
    return api<AuditPage>("audit/search?limit=10&after=" + after, "POST", {query: "", action});
  }
</script>
<script lang="ts">
  import {untrack} from "svelte";
  import Card from "../design/DesignCard.svelte";
  import PageHeader from "../design/Widgets/PageHeader.svelte";
  import AuditEvents from "../design/Widgets/AuditEvents.svelte";
  import Button from "../design/DesignButton.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";

  let {initial, lang, t, busy, act}: {
    initial: AuditPage; lang: string; t: (key:string)=>string; busy: boolean;
    act: (action:()=>Promise<void>)=>Promise<void>;
  } = $props();
  const actions = ["domain_created","domain_limits_changed","domain_deleted","domain_enabled","domain_disabled","account_created","account_limits_changed","account_deleted","account_enabled",
    "account_disabled","password_reset","admin_granted","admin_revoked","queue_policy_changed","content_threshold_changed","domain_content_threshold_changed","server_sender_spam","server_sender_inbox","server_sender_removed","domain_sender_spam","domain_sender_inbox","domain_sender_removed","delivery_retry_requested","delivery_cancelled","relay_test_requested","backup_schedule_changed","backup_requested","encrypted_backup_prepared","certificate_enrollment_requested","backup_verification_requested","backup_restore_requested"];
  let options = $derived([{value:"",name:t("auditAll")},...actions.map(value=>({value,name:t("audit_"+value)}))]);
  let page = $state(untrack(()=>initial));
  let cursors = $state([0]), action = $state("");
  let applied = $state("");

  async function load(history: number[], filter = applied) {
    const result = await readAudit(history[history.length-1],filter);
    page = result;
    cursors = history;
    applied = filter;
  }
</script>
<div class="page">
  <PageHeader title={t("auditLog")}/>
  <Card>
    <form class="audit-filter" onsubmit={(event)=>{event.preventDefault();act(()=>load([0],action));}}>
      <Dropdown {options} selected={action} label={t("auditAction")} change={value=>action=value} disabled={busy}/>
      <Button type="submit" icon="search" label={t("searchMail")} disabled={busy}/>
      <Button variant="secondary" icon="download" label={t("auditExport")} disabled={busy} onclick={()=>window.location.assign("/api/audit/export")}/>
    </form>
    <AuditEvents events={page.items} {lang} {t}/>
    {#if !page.items.length}<p>{t("auditEmpty")}</p>{/if}
    {#if cursors.length>1 || page.next!==null}
      <div class="pagination">
        <Button variant="secondary" size="small" icon="chevronLeft" label={t("queuePrevious")} disabled={busy || cursors.length===1} onclick={()=>act(()=>load(cursors.slice(0,-1)))}/>
        <span aria-live="polite">{cursors.length.toLocaleString(lang)}</span>
        <Button variant="secondary" size="small" icon="chevronRight" label={t("queueNext")} disabled={busy || page.next===null} onclick={()=>act(()=>load([...cursors,page.next!]))}/>
      </div>
    {/if}
  </Card>
</div>

<style>
  .pagination {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: var(--space-sm);
  }
  .audit-filter {
    grid-template-columns: minmax(0, 1fr) auto auto;
    align-items: center;
    gap: var(--space-sm);
  }
  .audit-filter > :global(.DesignDropdownButton) {
    min-width: 0;
  }
</style>
