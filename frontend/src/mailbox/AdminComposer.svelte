<script lang="ts">
  import {onMount} from "svelte";
  import {api,ApiError} from "../services/api";
  import {readAccounts,type Account,type Domain} from "../services/domain-directory";
  import Button from "../design/DesignButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import Editor from "../design/DesignDocumentEditor.svelte";
  let {domains,scope,t,close,reply}:{reply:{from:string;to:string;subject:string;quote:string}|null;domains:Domain[];scope:string;t:(key:string)=>string;close:(sent:boolean)=>void}=$props();
  let domain=$state(""), accounts=$state<Account[]>([]), account=$state("");
  let to=$state(""),subject=$state(""),markdown=$state(""),html=$state("");
  let busy=$state(false),error=$state("");
  const active=$derived(domains.filter(d=>d.active && (!scope || String(d.id)===scope)));
  function report(e:unknown){error=e instanceof ApiError?e.code:"network"}
  async function selectDomain(id:string,preferred?:string){
    domain=id;account="";accounts=[];error="";
    if(!id)return;
    busy=true;
    try{
      let cursor:number|null=null;
      const list:Account[]=[];
      do{
        const page=await readAccounts(Number(id),cursor);
        list.push(...page.items.filter(a=>a.active));cursor=page.next;
      }while(cursor!==null);
      accounts=list;const sender=preferred?list.find(a=>a.address===preferred):list[0];account=sender?String(sender.id):"";
    }catch(e){report(e)}finally{busy=false}
  }
  onMount(()=>{
    to=reply?.to??"";subject=reply?.subject??"";
    const initial=reply?active.find(d=>d.name===reply?.from.split("@").pop()):active[0];
    void selectDomain(initial?String(initial.id):"",reply?.from);
  });
  async function send(){
    if(busy||!account)return;
    busy=true;error="";
    try{await api("admin/mailbox/compose","POST",{account:Number(account),to,subject,markdown,html});close(true)}
    catch(e){report(e)}finally{busy=false}
  }
  export function canLeave(){return !busy && (!(to||subject||markdown.trim()) || window.confirm(t("dropEdits")))}
  function cancel(){if(canLeave())close(false)}
</script>
<form class="document" onsubmit={e=>{e.preventDefault();void send()}}>
  <h2>{t("newMail")}</h2>
  {#if !scope && active.length>1}
    <Dropdown label={t("domains")} options={active.map(d=>({value:String(d.id),name:d.name}))} selected={domain} change={selectDomain} disabled={busy}/>
  {/if}
  <div class="sender"><span>{t("fromMail")}</span>
    {#if accounts.length}<Dropdown variant="quiet" label={t("fromMail")} options={accounts.map(a=>({value:String(a.id),name:a.address}))} selected={account} change={v=>account=v} disabled={busy}/>
    {:else}<span>{t(busy?"loading":"sendersUnavailable")}</span>{/if}
  </div>
  <div class="recipient"><span aria-hidden="true">{t("toMail")}</span><Field label={t("toMail")} hideLabel bind:value={to} disabled={busy}/></div>
  <div class="subject"><Field label={t("subjectMail")} placeholder={t("subjectMail")} hideLabel bind:value={subject} required={false} disabled={busy}/></div>
  <Editor initialQuote={reply?.quote} {t} bind:text={markdown} bind:html disabled={busy}/>
  {#if error}<p role="alert">{t(error)}</p>{/if}
  <div class="actions">
    <Button variant="plain" disabled={busy} onclick={cancel}>{t("cancelEdit")}</Button>
    <Button type="submit" icon="send" disabled={busy||!account||!to.trim()}>{t("sendMail")}</Button>
  </div>
</form>
<style>
  .document{display:grid;gap:var(--space-md);min-width:0;padding:var(--space-xl);border-radius:var(--radius-lg);background:var(--color-surface-raised)}
  h2{margin:0 0 var(--space-sm)}
  .sender,.recipient{display:grid;grid-template-columns:calc(var(--space-lg)*5) minmax(0,1fr);align-items:center;gap:var(--space-sm);border-bottom:var(--size-border) solid var(--color-divider);min-height:var(--size-hit-touch)}
  .sender>span,.recipient>span{color:var(--color-text-secondary)}
  .sender :global(.DesignDropdownButton){justify-self:start;max-width:100%}
  .recipient :global(.control),.subject :global(.control){border-color:transparent;background:transparent}
  .subject :global(input){font-size:var(--text-display-size);font-weight:var(--text-display-weight)}
  .actions{display:flex;justify-content:flex-end;gap:var(--space-sm);border-top:var(--size-border) solid var(--color-divider);padding-top:var(--space-lg)}
  @media(max-width:600px){.document{padding:var(--space-md)}}
</style>
