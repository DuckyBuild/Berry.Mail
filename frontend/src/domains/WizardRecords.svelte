<script lang="ts">
  import {onDestroy} from "svelte";
  import Button from "../design/DesignButton.svelte";
  import {copyText} from "../services/clipboard";
  import {recordResult, type CheckedRecord, type RecordRow} from "./setupGuide";
  let {rows, checked, t}: {rows:(RecordRow & {status?:string})[]; checked:CheckedRecord[]; t:(key:string)=>string}=$props();
  let copied=$state(""), notice=$state(""), timer:ReturnType<typeof setTimeout>;
  async function copy(key:string, value:string){
    const result=await copyText(value);
    clearTimeout(timer);
    notice=result;
    copied=result==="dnsCopied"?key:"";
    timer=setTimeout(()=>{copied="";notice="";},1800);
  }
  onDestroy(()=>clearTimeout(timer));
</script>
<p>{t("wizardCopyHelp")}</p>
<div class="table-scroll">
  <table><thead><tr>{#each ["wizardType","dnsRelative","dnsValue","dnsPriority","wizardStatus"] as label}<th scope="col">{t(label)}</th>{/each}</tr></thead>
    <tbody>{#each rows as row}
      <tr><td>{row.kind}</td>{#each [row.relative_name || row.fqdn,row.value] as value,j}
        {@const key=JSON.stringify([row.kind,row.fqdn,row.value,j])}
        <td><span class="copy-cell" class:copied={copied===key} title={value}>
          <Button variant="plain" size="small" icon={copied===key?"check":"copy"} onclick={()=>copy(key,value)}>{value}</Button>
        </span></td>
      {/each}<td>{row.priority??"—"}</td><td>{t("dns_"+(row.status??recordResult(checked,row)?.status??"pending"))}</td></tr>
    {/each}</tbody>
  </table>
</div>
<span role="status">{notice ? t(notice) : ""}</span>
<style>
  .table-scroll{min-width:0;overflow-x:auto;border:var(--size-border) solid var(--color-divider);border-radius:var(--radius-md)}
  table{width:100%;border-collapse:collapse;font-variant-numeric:tabular-nums}
  td,th{white-space:nowrap;text-align:start;padding:var(--space-sm);border-bottom:var(--size-border) solid var(--color-divider)}
  th{background:var(--color-surface)}
  .copy-cell{display:inline-flex;max-width:calc(var(--space-xxxl)*6);vertical-align:middle}
  .copy-cell :global(button){cursor:copy}
  .copy-cell.copied :global(svg){color:var(--color-success)}
  p{margin:0}
</style>
