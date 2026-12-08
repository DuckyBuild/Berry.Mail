<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import {onMount} from "svelte";
  import {api, ApiError, type Page} from "../services/api";
  import {formatBytes} from "../services/format";
  import type {Domain} from "../services/domain-directory";
  import Card from "../design/DesignCard.svelte";
  import NavList from "../design/DesignNavList.svelte";
  import DomainDropdown from "../domains/DomainDropdown.svelte";
  import Button from "../design/DesignButton.svelte";
  let {t,lang}:{t:(key:string)=>string;lang:string}=$props();
  const folders = [
    {id:"Inbox",icon:"mailbox"}, {id:"Outbox",icon:"clock"}, {id:"Sent",icon:"send"},
    {id:"Spam",icon:"security"}, {id:"Trash",icon:"trash"}
  ] as const;
  import Outbox from "./Outbox.svelte";
  import AdminComposer from "./AdminComposer.svelte";
  let reply=$state<{from:string;to:string;subject:string;quote:string}|null>(null);
  let composer=$state<ReturnType<typeof AdminComposer>>();
  export function canLeave(){return composer?.canLeave()??true}
  function leaveComposer(){
    if(!canLeave())return false;
    composing=false;
    return true;
  }
  function startCompose(){
    submitted=false;composing=true;
  }
  function quotedText(preview:Preview){
    if(preview.text)return preview.text;
    const parsed=document.createElement("template");
    parsed.innerHTML=preview.html??"";
    for(const node of parsed.content.querySelectorAll("br,p,div,li,tr,blockquote,h1,h2,h3,h4,h5,h6"))node.after("\n");
    return parsed.content.textContent?.trim()??"";
  }
  let composing=$state(false), submitted=$state(false);
  import BodyFrame from "./MailBodyFrame.svelte";
  import Icon from "../design/DesignIcon.svelte";
  type Entry={uid:number;mailbox:number;address:string;date:number;bytes:number};
  let domains=$state<Domain[]>([]), domain=$state(""), folder=$state("Inbox"), offset=$state(0);
  let busy=$state(true), error=$state(""), more=$state(false), entries=$state<Entry[]>([]);
  type Preview={text:string|null;html:string|null};
  let selected=$state<Entry|null>(null), body=$state<Preview|null>(null);
  let readError=$state("");
  function selectEntry(entry:Entry|null){
    selected=entry;body=null;readError="";
  }
  async function openBody(){
    if(!selected || busy)return;
    busy=true;readError="";
    try{
      body=await api<Preview>("admin/mailbox/"+selected.mailbox+"/"+selected.uid+"/preview");
    }catch(e){
      readError=e instanceof ApiError?e.code:"network";
    }finally{busy=false}
  }
  let pageSize=$state(10);
  async function messageAction(action:"delete"|"reply"|"restore"){
    if(!selected || busy)return;
    const permanent=folder==="Trash";
    if(action==="delete" && permanent && !window.confirm(t("confirmPermanentDelete")))return;
    busy=true;readError="";
    const path="admin/mailbox/"+selected.mailbox+"/"+selected.uid;
    try{
      if(action==="reply"){
        const target=await api<{to:string[];subject:string}>(path+"/reply-target");
        const preview=body??await api<Preview>(path+"/preview");
        reply={from:selected.address,to:target.to.join(", "),subject:target.subject,quote:quotedText(preview)};
        startCompose();
      }else{
        if(action==="restore")await api(path+"/restore","POST",{});
        else await api(path+"/remove","POST",{permanent});
        if(offset && entries.length===1)offset-=pageSize;
        await load();
      }
    }catch(e){readError=e instanceof ApiError?e.code:"network"}
    finally{busy=false}
  }
  let domainsLoaded=false;
  async function load(){
    selectEntry(null);busy=true;error="";entries=[];more=false;
    try {
      if(!domainsLoaded){
        let after:number|null=null;
        const list:Domain[]=[];
        do {
          const page:Page<Domain>=await api("domains"+(after===null?"":"?after="+after));
          list.push(...page.items);after=page.next;
        } while(after!==null);
        domains=list;domainsLoaded=true;
      }
      if(folder==="Outbox")return;
      const query=new URLSearchParams({folder,offset:String(offset)});
      if(domain)query.set("domain",domain);
      const page=await api<{items:Entry[];more:boolean;page_size:number}>("admin/mailbox?"+query);
      entries=page.items;more=page.more;pageSize=page.page_size;
    } catch(e){error=e instanceof ApiError?e.code:"network"}
    finally{busy=false}
  }
  onMount(()=>{void load()});
</script>
<div class="stack mailbox-page">
  <PageTitle title={t("mailbox")}/>
  <Card flush>
  <div class="mail-layout" class:writing={composing} style:--page-rows={pageSize}>
  <nav aria-label={t("mailbox")}>
    <DomainDropdown variant="quiet" label={t("domains")} options={[{value:"",name:t("mailboxAllDomains")},...domains.map(d=>({value:String(d.id),name:d.name}))]} selected={domain} disabled={busy} change={v=>{if(v===domain || !leaveComposer())return;domain=v;offset=0;void load()}}/>
    <NavList kind="button" label={t("mailbox")} current={composing?"compose":folder} disabled={busy}
      items={[{id:"compose",text:t("newMail"),icon:"compose"},...folders.map(item=>({...item,text:t("folder"+item.id)}))]}
      select={name=>{
        if(name==="compose"){if(composing)return;selectEntry(null);reply=null;startCompose();return}
        if(!leaveComposer())return;
        folder=name;offset=0;void load();
      }}/>
  </nav>
  <section aria-live="polite" aria-label={t("folder"+folder)}>
  {#if submitted}<p role="status">{t("mailSubmitted")}</p>{/if}
  {#if composing}<AdminComposer bind:this={composer} {reply} {domains} scope={domain} {t} close={sent=>{composing=false;submitted=sent;if(sent){folder="Sent";offset=0;void load()}}}/>
  {:else if selected}
    <div class="reader-tools"><Button size="small" variant="plain" icon="chevronLeft" disabled={busy} onclick={()=>selectEntry(null)}>{t("back")}</Button>
      <div class="reader-actions">
        <Button size="small" variant="plain" icon="trash" destructive disabled={busy} onclick={()=>messageAction("delete")}>{t("mailDelete")}</Button>
        {#if folder==="Trash"}<Button size="small" variant="plain" icon="refresh" disabled={busy} onclick={()=>messageAction("restore")}>{t("restoreMail")}</Button>
        {:else}<Button size="small" variant="plain" icon="reply" disabled={busy} onclick={()=>messageAction("reply")}>{t("replyMail")}</Button>{/if}
      </div>
    </div>
    {#if body && readError}<p role="alert">{t(readError)}</p>{/if}
    <strong>{selected.address}</strong>
    {#if body}
      {#if body.html}<BodyFrame title={t("message")} html={body.html}/>
      {:else}<pre>{body.text || t("mailBodyEmpty")}</pre>{/if}
    {:else if busy}<!-- The shared loading indicator is shown while the request is pending. -->
    {:else}
      <p role="alert">{t(readError)}</p><Button onclick={openBody}>{t("retry")}</Button>
    {/if}
  {:else if busy}<!-- The shared loading indicator is shown while the request is pending. -->
  {:else if error}<p role="alert">{t(error)}</p><Button onclick={load}>{t("retry")}</Button>
  {:else if folder==="Outbox"}
    {#key domain}<Outbox {domain} {lang} {t}/>{/key}
  {:else if !entries.length}<p class="folder-empty">{t("emptyFolder")}</p>
  {:else}<ul class="messages">
    {#each entries as entry (entry.mailbox+"-"+entry.uid)}
      <li><button class="message-row" onclick={()=>{selectEntry(entry);void openBody()}}>
        <span class="mark"><Icon name="mailbox"/></span>
        <strong class="address">{entry.address}</strong>
        <span class="metadata"><time datetime={new Date(entry.date*1000).toISOString()}>{new Date(entry.date*1000).toLocaleString(lang)}</time><span>{formatBytes(entry.bytes,lang)}</span></span>
        <Icon name="chevronRight"/>
      </button></li>
    {/each}
  </ul>{/if}
  {#if !composing && !selected && (offset || more)}<div class="actions pagination">
    <Button disabled={busy||offset===0} onclick={()=>{offset-=pageSize;void load()}}>{t("queuePreviousShort")}</Button>
    <span aria-current="page">{(1+offset/pageSize).toLocaleString(lang)}</span>
    <Button disabled={busy||!more} onclick={()=>{offset+=pageSize;void load()}}>{t("queueNextShort")}</Button>
  </div>{/if}
  </section>
  </div>
  </Card>
</div>
<style>
  .mailbox-page { inline-size: 100%; grid-template-columns: minmax(0, 1fr); }
  .mail-layout {
    inline-size: 100%;
    min-inline-size: 0;
    contain: inline-size;
    /* Reserve one full page of two-line rows, separators and page controls. */
    --row-height: max(var(--size-hit-touch), calc(2 * var(--text-body-line) + var(--space-xs) + 2 * var(--space-sm)));
    min-block-size: calc(var(--page-rows) * (var(--row-height) + var(--size-border)) - var(--size-border) + 3 * var(--space-sm) + var(--button-medium-height));
  }
  @media (max-width: 600px) {
    .mail-layout { --button-medium-height: var(--size-hit-touch); }
    .mail-layout.writing { align-content: start; }
  }
  .pagination{justify-content:center}
  .reader-tools,.reader-actions{display:flex;align-items:center;flex-wrap:wrap;gap:var(--space-xs)}
  .reader-actions{margin-inline-start:auto}
  .mail-layout{padding:var(--space-sm);display:grid;grid-template-columns:min(36%,calc(var(--space-xxxl)*4)) minmax(0,1fr);gap:var(--space-lg);align-items:start}
  nav{align-self:stretch;align-content:start;border-inline-end:var(--size-border) solid var(--color-divider);padding-inline-end:var(--space-sm)}
  nav,section{display:grid;gap:var(--space-sm);min-width:0}
  section{grid-template-columns:minmax(0,1fr);overflow-wrap:anywhere}
  :global(.scroll):has(.mailbox-page) { scrollbar-gutter: stable; }
  section:has(> :global(.folder-empty)) {
    align-self: stretch;
    grid-template: minmax(0, 1fr) / minmax(0, 1fr);
  }
  section:has(> :global(.folder-empty)) > :global(*) { grid-area: 1 / 1; align-self: start; }
  section:has(> :global(.folder-empty)) > :global(.folder-empty) { place-self: center; margin: 0; text-align: center; }
  section:has(> :global(.folder-empty)) > .pagination { align-self: end; }
  .messages{list-style:none;padding:0;margin:0}
  li+li{border-top:var(--size-border) solid var(--color-divider)}
  .message-row{width:100%;min-height:var(--size-hit-touch);display:flex;align-items:center;gap:var(--space-sm);padding:var(--space-sm) var(--space-xs);border:0;background:transparent;color:var(--color-text);text-align:start;font:inherit;cursor:pointer}
  .message-row:hover,.message-row:focus-visible{background:var(--color-selected)}
  .mark{color:var(--color-brand-accent)}
  .address{flex:1;min-width:0}
  .metadata{display:grid;gap:var(--space-xs);text-align:end;color:var(--color-text-secondary);font-size:var(--text-caption-size);font-variant-numeric:tabular-nums}
  strong{overflow-wrap:anywhere}
  pre{white-space:pre-wrap;overflow-wrap:anywhere;font:inherit}
  @media(max-width:600px){.writing nav{border-inline-end:0;padding-inline-end:0;border-block-end:var(--size-border) solid var(--color-divider);padding-block-end:var(--space-sm)}.writing{grid-template-columns:minmax(0,1fr)}.message-row{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr)}.mark,.message-row>:global(svg){display:none}}
</style>
