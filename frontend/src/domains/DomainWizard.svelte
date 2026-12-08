<script lang="ts">
  import {spfConfirmations,isConfirmed,confirmSenders} from "./spfConfirmation";
  import {onMount,tick,untrack} from "svelte";
  import {api,ApiError} from "../services/api";
  import {readAccounts,type Domain} from "../services/domain-directory";
  import Button from "../design/DesignButton.svelte";
  import DomainNameField from "./DomainNameField.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Password from "../design/DesignPasswordField.svelte";
  import Records from "./WizardRecords.svelte";
  import {type CheckedRecord,type Plan,type Policy,wizardPolicyRows} from "./setupGuide";
  let {initial,t,close}: {initial:Domain|null;t:(key:string)=>string;close:(changed:boolean)=>void}=$props();
  let dialog:HTMLDialogElement;
  let domain=$state<Domain|null>(untrack(()=>initial)),name=$state(untrack(()=>initial?.name??""));
  let step=$state(untrack(()=>initial?1:0)), busy=$state(false),error=$state(""),changed=$state(false);
  let host=$state(""),ip=$state(""),plan=$state<Plan|null>(null),checked=$state<CheckedRecord[]>([]);
  let policies=$state<{spf:Policy|null;dmarc:Policy|null}>({spf:null,dmarc:null});
  let saved=$state(false);
  let recordList = $state<HTMLDivElement>();
  let pendingConfirmation=$state(false);
  const addressChanged=$derived((ip.trim()||null)!==(plan?.settings?.ipv4??null));
  const directOnly=$derived(addressChanged?pendingConfirmation:!!(domain&&plan&&isConfirmed($spfConfirmations,domain.id,plan)));
  function toggleConfirmation(checked:boolean){
    policies.spf=null;
    if(addressChanged){pendingConfirmation=checked;return}
    if(domain&&plan){confirmSenders(domain.id,plan,checked);void work(inspectSpf)}
  }
  const rows=$derived(plan?[...plan.records,...wizardPolicyRows(plan,policies)]:[]);
  let local=$state(""),password=$state(""),recipient=$state(""),code=$state(""),factor=$state(false),creating=$state(false);
  let marker=$state(""),result=$state(""),submitted=$state(false);
  const endpoint=$derived("domains/"+domain?.id);
  async function work(fn:()=>Promise<void>){
    if(busy)return;
    busy=true;error="";
    try{await fn()}catch(e){error=e instanceof ApiError?e.code:"network";if(error==="factor_required")factor=true}finally{busy=false}
  }
  async function readPlan(){
    plan=await api<Plan>(endpoint+"/dns");
    host=plan.settings?.hostname??"mail."+domain!.name;ip=plan.settings?.ipv4??"";
    checked=plan.verification?.results.length===plan.records.length?plan.records.map((record,i)=>({record,checked_at:plan!.verification!.checked_at,...plan!.verification!.results[i]})):[];
  }
  onMount(()=>{dialog.showModal();if(domain)void work(async()=>{await readPlan();await refreshChecks()})});
  async function register(){
    const registering = !domain;
    if(!domain){
      const canonical=name.trim().toLowerCase();
      const {id}=await api<{id:number}>("domains","POST",{name:canonical});
      domain={id,name:canonical,active:true};changed=true;
    }
    step=1;await readPlan();
    if(registering && !plan?.settings) await generate();
    else await refreshChecks();
  }
  async function generate(showRecords = false){
    saved=false;
    if(!plan)await readPlan();
    const confirmed=directOnly;
    plan=await api<Plan>(endpoint+"/dns","PUT",{hostname:host.trim(),ipv4:ip.trim()||null,ipv6:plan?.settings?.ipv6??null,ipv6_confirmed:plan?.settings?.ipv6_confirmed??false});
    confirmSenders(domain!.id,plan,confirmed);pendingConfirmation=false;
    saved=true;changed=true;checked=[];policies={spf:null,dmarc:null};
    if(showRecords){
      await tick();
      recordList?.scrollIntoView({block:"nearest"});
    }
    await inspect();
  }
  async function inspect(){
    await inspectSpf();
    policies.dmarc=await api<Policy>(endpoint+"/dns/dmarc","POST");
  }
  async function inspectSpf(){
    policies.spf=await api<Policy>(endpoint+"/dns/spf","POST",{direct_senders:directOnly&&plan?.delivery_mode!=="relay"?plan?.records.filter(r=>r.kind==="A"||r.kind==="AAAA").map(r=>r.value):[]});

  }
  async function refreshChecks(){
    if(plan?.settings)await verify();
    else await inspect();
  }
  async function verify(){
    checked=await api<CheckedRecord[]>(endpoint+"/dns/verify","POST");
    await inspect();
  }
  async function next(){
    if(step===0){await register();return}
    if(step===1){
      if(!plan || host.trim()!==plan.settings?.hostname || (ip.trim()||null)!==plan.settings?.ipv4)await generate();
      const accounts=await readAccounts(domain!.id);
      creating=!accounts.items.length;
      if(!local)local=accounts.items.find(a=>a.active)?.address.split("@")[0]??"";
      step=2;return;
    }
    if(creating && (local.trim() || password)){
      await createAccount();
    }
    close(changed);
  }
  async function createAccount(){
      await api(endpoint+"/accounts","POST",{local:local.trim(),password});
      creating=false;changed=true;
  }
  async function test(check:boolean){
    if(creating)await createAccount();
    if(!recipient.trim()){
      result="wizardAccountCreated";return;
    }
    const response=await api<{marker:string;received:boolean}>(endpoint+"/mail-test","POST",{
      address:local.trim()+"@"+domain!.name,password,recipient:recipient.trim(),code:factor?code:undefined,marker:check?marker:undefined
    });
    marker=response.marker;submitted=true;code="";
    result=check?(response.received?"wizardReceived":"wizardWaiting"):"wizardQueued";
  }
  function finish(){if(!busy)close(changed)}
  const titles=["domainStep","dnsTitle","wizardMailTest"];
</script>
<dialog bind:this={dialog} aria-labelledby="wizard-heading" oncancel={e=>{e.preventDefault();finish()}}>
  <header><small>{step+1} / 3</small><Button size="small" variant="plain" disabled={busy} onclick={finish}>{t("closeMenu")}</Button></header>
  <div class="wizard">
    <h2 id="wizard-heading">{t(titles[step])}</h2>
    {#if step===0}
      <form id="register-domain" onsubmit={e=>{e.preventDefault();void work(register)}}>
        <DomainNameField label={t("domainName")} bind:value={name} disabled={busy||!!domain}/>
      </form>
    {:else if step===1}
      <strong>{domain?.name}</strong>
      <form onsubmit={e=>{e.preventDefault();void work(()=>generate(true))}}>
        <div class="inputs"><Field label={t("dnsHost")} bind:value={host} disabled={busy}/>
          <div oninput={()=>{pendingConfirmation=false;policies.spf=null}}><Field label={t("dnsV4")} bind:value={ip} disabled={busy} required={false}/></div></div>
        <p><strong>{t("dnsProviderCloudflare")}</strong> · {t("dnsGuideCloudflare")}</p>
        <strong>{t("spfTitle")}</strong>
        {#if policies.spf}<p>{t("spf_"+policies.spf.state)}</p>{/if}
        {#if plan?.delivery_mode==="relay"}<p>{t("spfRelay")}</p>
        {:else}<p>{t("wizardSpfHelp")}</p><label><input type="checkbox" checked={directOnly} onchange={e=>toggleConfirmation(e.currentTarget.checked)} disabled={busy}/> {t("spfDirect")}</label>{/if}
        {#if policies.spf?.state==="missing"}<p>{t("wizardSpfTxt")}</p>{/if}
        <div><Button type="submit" size="small" variant="secondary" disabled={busy}>{t("dnsGenerate")}</Button></div>
        {#if saved && host.trim()===plan?.settings?.hostname && (ip.trim()||null)===plan?.settings?.ipv4}<p role="status">{t("dnsSaved")}</p>{/if}
        {#if error}<p role="alert">{t(error)}</p>{/if}
      </form>
      {#if rows.length}<div bind:this={recordList}><Records {rows} {checked} {t}/></div>
        {#if policies.dmarc}<small>{t("dmarcTitle")} · {t("dmarc_"+policies.dmarc.state)}</small>{/if}
        <div><Button size="small" variant="secondary" disabled={busy} onclick={()=>work(verify)}>{t("dnsVerify")}</Button></div>
      {/if}
    {:else}
      <p>{t("wizardReplyHelp")}</p>
      <form onsubmit={e=>{e.preventDefault();void work(()=>test(submitted))}}>
        <Field label={t("localPart")} bind:value={local} disabled={busy||submitted} suffixText={domain ? "@"+domain.name : undefined}/>
        <Password label={t("password")} show={t("showPassword")} hide={t("hidePassword")} bind:value={password} autocomplete={creating?"new-password":"current-password"} disabled={busy}/>
        <Field label={t("wizardRecipient")} type="email" required={false} bind:value={recipient} disabled={busy||submitted}/>
        {#if factor}<Field label={t("factorCode")} bind:value={code} autocomplete="one-time-code" disabled={busy}/>{/if}
        <div><Button type="submit" size="small" disabled={busy||(!creating&&!recipient.trim())}>{t(submitted?"wizardCheckReply":creating?(recipient.trim()?"wizardCreateSend":"accountStep"):"wizardSend")}</Button></div>
      </form>
      {#if result}<p role="status">{t(result)}</p>{/if}
    {/if}
    {#if error && step!==1}<p role="alert">{t(error)}</p>{/if}
  </div>
  <footer><Button size="small" variant="secondary" disabled={busy||step===0} onclick={()=>{step--;error=""}}>{t("back")}</Button>
      <Button size="small" disabled={busy||(step===0&&!name.trim())} onclick={()=>work(next)}>{t(step===2?"wizardFinish":"queueNextShort")}</Button></footer>
</dialog>
<style>
  dialog{width:min(calc(100% - var(--space-xl)),var(--breakpoint-regular));max-height:calc(100dvh - var(--space-xl));padding:0;border:var(--size-border) solid var(--color-border);border-radius:var(--radius-lg);background:var(--color-surface-raised);color:var(--color-text);box-shadow:var(--shadow-mid)}
  dialog[open]{display:flex;flex-direction:column;overflow:hidden}
  dialog::backdrop{background:var(--color-text);opacity:.4}
  .wizard{min-height:0;overflow-y:auto;overscroll-behavior:contain;display:grid;grid-template-columns:minmax(0,1fr);gap:var(--space-lg);padding:var(--space-xl)}
  header,footer{display:flex;align-items:center;gap:var(--space-sm)}header,footer{
    flex:none;
    padding:var(--space-sm) var(--space-xl);
    background:var(--color-surface);
  }
  header{justify-content:space-between;border-bottom:var(--size-border) solid var(--color-divider)}
  footer{justify-content:flex-end;border-top:var(--size-border) solid var(--color-divider)}
  .inputs{display:grid;gap:var(--space-md);grid-template-columns:repeat(auto-fit,minmax(min(100%,calc(var(--space-xxxl)*4)),1fr))}
  h2,p{margin:0}
</style>
