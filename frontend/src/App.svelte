<script lang="ts">
  import PageTitle from "./design/Widgets/PageTitle.svelte";
  import DnsConfiguration from "./domains/DnsConfiguration.svelte";
  import type { Plan as DnsPlan } from "./domains/setupGuide";
  import MailQueue, { readQueue, type QueuePage } from "./pages/MailQueue.svelte";
  import type {DailyTraffic} from "./design/Widgets/TrafficTable.svelte";
  import MonthlyForwarding, {type MonthlyUsage} from "./domains/MonthlyForwarding.svelte";
  import Card from "./design/DesignCard.svelte";
  import LoadingBar from "./design/DesignLoadingBar.svelte";
  import { pendingRequests } from "./services/api";
  import TrafficPanel from "./design/Widgets/TrafficPanel.svelte";
  import {setPageTitle} from "./design/Widgets/pageTitle";
  import NavBars from "./design/Widgets/NavBars.svelte";
  import AuthPanel from "./design/Widgets/AuthPanel.svelte";
  import StampMark from "./design/Widgets/StampMark.svelte";
  import { berryArt, showFavicon, type Berry } from "./design/Widgets/berryArt";
  import type { IconName } from "./design/DesignIcon.svelte";
  import AuditLog, {readAudit,type AuditPage} from "./pages/AuditLog.svelte";
  import Overview from "./pages/Overview.svelte";
  import Backups from "./pages/Backups.svelte";
  import SenderRules, {readRules, thresholdPath, type RulePage} from "./domains/SenderRules.svelte";
  import Administrators, {readAdmins, type AdminPage} from "./domains/Administrators.svelte";
  import Aliases from "./domains/Aliases.svelte";
  import { readAliasDirectory, readAccounts, type Account, type Domain, type DomainSummary, type Page } from "./services/domain-directory";
  import DomainList from "./domains/DomainList.svelte";
  import DomainSection from "./domains/DomainSection.svelte";
  import DomainAccounts from "./domains/DomainAccounts.svelte";
  import DomainNameField from "./domains/DomainNameField.svelte";
  import DomainWizard from "./domains/DomainWizard.svelte";
  import DomainOverview from "./domains/DomainOverview.svelte";
  import DomainHeader from "./domains/DomainHeader.svelte";
  import type { DomainTool } from "./domains/domain-tools";
  import AccountRow from "./domains/AccountRow.svelte";
  import AccountSecurity from "./pages/AccountSecurity.svelte";
  import Limits, {type LimitsView,type Usage} from "./pages/Limits.svelte";
  import AdminMailbox from "./mailbox/AdminMailbox.svelte";
  import Mailbox from "./mailbox/Mailbox.svelte";
  import { takeSetupToken } from "./services/setup-token";
  import { onMount } from "svelte";
  import Button from "./design/DesignButton.svelte";
  import Field from "./design/DesignTextField.svelte";
  import Password from "./design/DesignPasswordField.svelte";
  import Dropdown from "./design/DesignDropdownButton.svelte";
  import { api, ApiError } from "./services/api";
  import { chooseLocale, translate } from "./services/language";
  import { loadTheme, selectTheme, themes } from "./services/theme";
  let theme = $state(loadTheme());
  $effect(() => showFavicon(theme));
  let composing=$state(false);
  let adminMailbox=$state<ReturnType<typeof AdminMailbox>>();
  let loginCode = $state(""), showLoginCode = $state(false);
  let passwordChanged=$state(false);
  let setupToken = $state(takeSetupToken() ?? "");
  let promptForToken = $state(false);
  const modules = import.meta.glob<Record<string, string>>("./locales/*.json", {
    eager: true,
    import: "default",
  });
  const resources = Object.fromEntries(
    Object.entries(modules).map(([p, v]) => [
      p.split("/").pop()!.slice(0, -5),
      v,
    ]),
  );
  const tags = Object.keys(resources);
  const names = tags.map((value) => ({
    value,
    name:
      new Intl.DisplayNames([value], { type: "language" }).of(value) ?? value,
  }));
  type Screen =
    | "backups"
    | "domainDetail"
    | "loading"
    | "setup"
    | "login"
    | "security"
    | "limits"
    | "audit"
    | "overview"
    | "queue"
    | "domainTraffic"
    | "serverRules"
    | "senderRules"
    | "administrators"
    | "aliases"
    | "dns"
    | "domains"
    | "domain"
    | "accounts"
    | "account"
    | "mailbox"
    | "failed";
  let currentTitle=$state("");
  setPageTitle({placement:()=>!roles?"page":screen==="domainDetail"?"section":"header",show:title=>currentTitle=title});
  let screen = $state<Screen>("loading"),
    lang = $state(chooseLocale(tags, null, navigator.languages, "en")),
    serverLang = "en",
    chosenBeforeLogin = false,
    pref = $state<string | null>(null);
  let roles = $state<{ server_admin: boolean; domain_admin: boolean } | null>(
    null,
  );
  let login = $state(""),
    password = $state(""),
    name = $state(""),
    newPassword = $state(""),
    busy = $state(false),
    error = $state("");
  let domains = $state<DomainSummary[]>([]),
    accounts = $state<Account[]>([]),
    selected = $state<Domain | null>(null),
    next = $state<number | null>(null);
  const t = (key: string) => translate(resources, lang, key);
  $effect(() => {
    document.documentElement.lang = lang;
    document.title = t("product");
  });
  async function act(fn: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = "";
    try {
      await fn();
    } catch (e) {
      if (e instanceof ApiError && e.status === 401 && roles) {
        roles = null;
        screen = "login";
        password = "";
      }
      const code = e instanceof ApiError ? e.code : "network";
      error = code in resources.en ? code : "error";
      if (screen === "loading") screen = "failed";
    } finally {
      busy = false;
    }
  }
  let wizard = $state<{domain:Domain|null}|null>(null);
  async function loadDomains(more = false) {
    const page = await api<Page<DomainSummary>>(
      "domains" + (more ? "?after=" + next : ""),
    );
    domains = more ? [...domains, ...page.items] : page.items;
    next = page.next;
    name = "";
    selected = null;
    screen = "domains";
  }
  let auditPage = $state<AuditPage|null>(null);
  async function loadAudit() {
    auditPage = await readAudit();
    screen = "audit";
  }
  let queuePage=$state<QueuePage|null>(null);
  async function loadQueue() {
    queuePage=await readQueue();
    screen="queue";
  }
  let trafficDays = $state<DailyTraffic[]>([]);
  let forwardingMonths = $state<MonthlyUsage[]>([]);
  async function loadTraffic(domain: Domain) {
    const base = "domains/" + domain.id;
    [trafficDays, forwardingMonths] = await Promise.all([api<DailyTraffic[]>(base + "/traffic"), api<MonthlyUsage[]>(base + "/forwarding-usage")]);
    selected = domain;
    screen = "domainTraffic";
  }
  let rulePage=$state<RulePage|null>(null);
  let ruleThreshold = $state<number|null>(null);
  async function loadRules(domain:Domain|null|"server"){
    const scope = domain === "server" ? domain : domain?.id ?? null;
    [rulePage, ruleThreshold] = await Promise.all([
      readRules(scope),
      api<number|null>(thresholdPath(scope)),
    ]);
    selected=domain === "server" ? null : domain;
    screen=domain === "server" ? "serverRules" : "senderRules";
  }
  let adminPage=$state<AdminPage|null>(null);
  async function loadAdmins(domain:Domain) {
    adminPage=await readAdmins(domain.id);
    selected=domain;
    screen="administrators";
  }
  let aliasDirectory=$state<Awaited<ReturnType<typeof readAliasDirectory>>|null>(null);
  async function loadAliases(d:Domain) {
    aliasDirectory=await readAliasDirectory(d.id);
    selected=d;screen="aliases";
  }
  let limitsView=$state<LimitsView|null>(null);
  async function loadLimits(scope:"domains"|"accounts",id:number,name:string) {
    const endpoint=scope+"/"+id+"/quota";
    limitsView={endpoint,name,domain:scope==="domains",usage:await api<Usage>(endpoint)};
    screen="limits";
  }
  let dnsPlan=$state<DnsPlan|null>(null);
  async function loadDns(domain:Domain) {
    dnsPlan=await api<DnsPlan>("domains/"+domain.id+"/dns");
    selected=domain;screen="dns";
  }
  async function loadAccounts(d: Domain, more = false) {
    const page = await readAccounts(d.id, more ? next : null);
    accounts = more ? [...accounts, ...page.items] : page.items;
    next = page.next;
    selected = d;
    name = "";
    newPassword = "";
    screen = "accounts";
  }
  type PageLocation = { screen: Screen; domainId?: number; accountId?: number; folderId?: number };
  let folderId = $state<number | undefined>();

  function rememberPage() {
    const location: PageLocation | null = roles ? {
      screen,
      domainId: selected?.id,
      accountId: screen === "limits" && limitsView && !limitsView.domain
        ? Number(limitsView.endpoint.split("/")[1]) : undefined,
      folderId: screen === "mailbox" ? folderId : undefined,
    } : null;
    history.replaceState({ ...history.state, mailPage: location }, "");
  }

  $effect(() => {
    if (!busy && screen !== "loading" && screen !== "failed") rememberPage();
  });

  async function restorePage(page: PageLocation) {
    if (!roles) return false;
    const target = page.screen;
    if (target === "mailbox") { folderId = roles.server_admin ? undefined : page.folderId; go(target); return true; }
    if (target === "security") { openSecurity(); return true; }
    if (roles.server_admin) {
      if (target === "queue") { await loadQueue(); return true; }
      if (target === "audit") { await loadAudit(); return true; }
      if (target === "serverRules") { await loadRules("server"); return true; }
      if (target === "backups") { go(target); return true; }
    } else {
      if (target === "senderRules" && !page.domainId) { await loadRules(null); return true; }
    }
    if (!(roles.server_admin || roles.domain_admin) || !sectionScreens.domains.includes(target)) return false;
    await loadDomains();
    if (target === "domain" && roles.server_admin) { go(target); return true; }
    if (!page.domainId || target === "domains") return true;
    while (next !== null && !domains.some(d => d.id === page.domainId)) await loadDomains(true);
    const domain = domains.find(d => d.id === page.domainId);
    if (!domain) return true;
    selected = domain;
    switch (target) {
      case "accounts": case "account":
        await loadAccounts(domain);
        if (target === "account") go(target);
        break;
      case "limits":
        if (page.accountId) {
          await loadAccounts(domain);
          while (next !== null && !accounts.some(a => a.id === page.accountId)) await loadAccounts(domain, true);
          const account = accounts.find(a => a.id === page.accountId);
          if (account) await loadLimits("accounts", account.id, account.address);
        } else await loadLimits("domains", domain.id, domain.name);
        break;
      case "aliases": await loadAliases(domain); break;
      case "domainTraffic": await loadTraffic(domain); break;
      case "dns": await loadDns(domain); break;
      case "senderRules": await loadRules(domain); break;
      case "administrators":
        if (roles.server_admin) await loadAdmins(domain);
        else go("domainDetail");
        break;
      default: go("domainDetail");
    }
    return true;
  }

  async function enter(page?: PageLocation) {
    roles = await api("session");
    pref = (await api<{ locale: string | null }>("preferences/language"))
      .locale;
    lang = chooseLocale(tags, pref, navigator.languages, serverLang);
    if (page && await restorePage(page)) return;
    if (roles?.server_admin) screen = "overview";
    else if (roles?.domain_admin) await loadDomains();
    else screen = "mailbox";
  }
  async function initialize() {
    screen = "loading";
    const setup = await api<{
      setup_required: boolean;
      setup_token_required?: boolean;
      default_locale: string;
    }>("setup");
    serverLang = setup.default_locale;
    lang = chooseLocale(tags, null, navigator.languages, serverLang);
    if (setup.setup_required) {
      promptForToken = !!setup.setup_token_required && !setupToken;
      screen = "setup";
      return;
    }
    setupToken = "";
    try {
      const navigation = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
      await enter(navigation?.type === "reload" ? history.state?.mailPage : undefined);
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) {
        roles = null;
        screen = "login";
      } else throw e;
    }
  }
  onMount(() => {
    function receiveSetupLink() {
      const token = takeSetupToken();
      if (!token || roles) return;
      setupToken = token;
      promptForToken = false;
      error = "";
    }
    function browserLanguageChanged() {
      if (roles ? pref !== null : chosenBeforeLogin) return;
      lang = chooseLocale(tags, null, navigator.languages, serverLang);
    }
    window.addEventListener("languagechange", browserLanguageChanged);
    window.addEventListener("hashchange", receiveSetupLink);
    void act(initialize);
    return () => {
      window.removeEventListener("languagechange", browserLanguageChanged);
      window.removeEventListener("hashchange", receiveSetupLink);
    };
  });
  async function submit() {
    if (screen === "setup" || screen === "login") {
      const chosen = lang;
      if (screen === "setup") {
        try {
          await api("setup", "POST", { login, password, locale: chosen, setup_token: setupToken.trim() || undefined });
          setupToken = "";
          serverLang = chosen;
        } catch (e) {
          if (e instanceof ApiError && e.status === 409) screen = "login";
          throw e;
        }
        screen = "login";
      }
      try {
        await api("session", "POST", { login, password, code: showLoginCode ? loginCode : undefined });
      } catch (e) {
        if (e instanceof ApiError && e.code === "factor_required") {
          showLoginCode = true;
          return;
        }
        throw e;
      }
      loginCode = "";
      showLoginCode = false;
      passwordChanged=false;
      password = "";
      login = "";
      if (chosenBeforeLogin)
        await api("preferences/language", "PUT", { locale: chosen });
      chosenBeforeLogin = false;
      await enter();
    } else if (screen === "domain") {
      const { id } = await api<{ id: number }>("domains", "POST", { name });
      const d = { id, name, active: true };
      await loadAccounts(d);
      screen = "account";
    } else if (screen === "account" && selected) {
      await api("domains/" + selected.id + "/accounts", "POST", {
        local: name,
        password: newPassword,
      });
      newPassword = "";
      await loadAccounts(selected);
    }
  }
  async function language(value: string) {
    if (roles) {
      if (value) await api("preferences/language", "PUT", { locale: value });
      else await api("preferences/language", "DELETE");
      pref = value || null;
    } else {
      chosenBeforeLogin = true;
    }
    lang = chooseLocale(tags, value || null, navigator.languages, serverLang);
  }
  function openSecurity(){
    error="";
    screen="security";
  }
  async function logout() {
    await api("session", "DELETE");
    await signedOut();
  }
  async function afterPasswordChange(){
    await signedOut();
    passwordChanged=true;
  }
  async function signedOut() {
    roles = null;
    folderId = undefined;
    rememberPage();
    pref = null;
    domains = [];
    accounts = [];
    aliasDirectory = null;
    limitsView = null;
    queuePage = null;
    selected = null;
    login = "";
    password = "";
    newPassword = "";
    await initialize();
  }
  function go(s: Screen) {
    error = "";
    name = "";
    newPassword = "";
    screen = s;
  }
  type Section = "spam" | "overview" | "domains" | "queue" | "audit" | "backups";
  const sectionScreens: Record<Section, Screen[]> = {
    overview: ["overview"],
    spam: ["serverRules"],
    queue: ["queue"],
    audit: ["audit"],
    backups: ["backups"],
    domains: ["domains", "domainDetail", "domain", "account", "accounts", "domainTraffic", "administrators", "aliases", "dns", "limits", "senderRules"],
  };
  const navItems = $derived(
    ((roles?.server_admin ? ["overview", "domains", "mailbox", "spam", "queue", "audit", "backups"]
      : roles?.domain_admin ? ["domains", "mailbox"] : roles ? ["mailbox"] : []) as (Section | "mailbox")[])
      .map((id) => ({ id, icon: id === "spam" ? "rules" as const : id as IconName, text: t(id === "overview" ? "dashboardMenu" : id === "spam" ? "spamMenu" : id === "queue" ? "mailQueue" : id === "audit" ? "auditLogMenu" : id) })),
  );
  const railActions = $derived(roles ? [
    ...(roles.server_admin ? [] : [{ id: "rules", icon: "rules" as IconName, text: t("personalSenderRules") }]),
    { id: "security", icon: "security" as IconName, text: t("accountSecurityMenu") },
    { id: "signOut", icon: "signOut" as IconName, text: t("signOut") },
  ] : []);
  const section = $derived(
    (Object.keys(sectionScreens) as Section[]).find((key) =>
      sectionScreens[key].includes(screen) && !(key === "domains" && screen === "senderRules" && !selected)) ?? null,
  );
  const railCurrent = $derived(
    screen === "mailbox" ? "mailbox"
      : screen === "security" ? "security"
      : screen === "senderRules" && !selected ? "rules"
      : section,
  );
  function openSection(id: string) {
    if (id === "overview") go("overview");
    else if (id === "spam" && roles?.server_admin) void act(() => loadRules("server"));
    else if (id === "queue") void act(loadQueue);
    else if (id === "audit") void act(loadAudit);
    else if (id === "backups") go("backups");
    else void act(() => loadDomains());
  }
  function openRail(id: string) {
    if(screen==="mailbox" && adminMailbox){
      if(id==="mailbox" || !adminMailbox.canLeave())return;
    }
    if (id === "mailbox") go("mailbox");
    else if (id === "rules") void act(() => loadRules(null));
    else if (id === "security") { if (screen !== "security") openSecurity(); }
    else if (id === "signOut") void act(logout);
    else openSection(id);
  }
  function openDomain(d: Domain, to: DomainTool) {
    selected = d;
    void act(() => to === "accounts" ? loadAccounts(d) : to === "limits" ? loadLimits("domains", d.id, d.name)
      : to === "admins" ? loadAdmins(d) : to === "aliases" ? loadAliases(d) : to === "traffic" ? loadTraffic(d)
      : to === "rules" ? loadRules(d) : loadDns(d));
  }
  let directoryRevision = $state(0);
  const selectedIndex = $derived(selected ? domains.findIndex((d) => d.id === selected!.id) : -1);
  const selectedSummary = $derived(selectedIndex >= 0 ? domains[selectedIndex] : null);
  /** 목록을 다시 읽어 최신 요약으로 도메인 상세를 연다. 목록에 없으면 목록을 보인다. */
  async function openDomainDetail(d: Domain) {
    await loadDomains();
    const found = domains.find((item) => item.id === d.id);
    if (found) {
      selected = found;
      screen = "domainDetail";
    }
  }
  const backToDomain = () => { if (selected) void act(() => openDomainDetail(selected!)); };
  const domainTab = $derived(
    screen === "domainDetail" ? "overview"
      : screen === "accounts" || screen === "account" || (screen === "limits" && !limitsView?.domain) ? "accounts"
      : screen === "limits" ? "limits"
      : screen === "administrators" ? "admins"
      : screen === "domainTraffic" ? "traffic"
      : screen === "senderRules" ? "rules"
      : screen === "aliases" || screen === "dns" ? screen
      : null,
  );
  const step = $derived(
    screen === "setup"
      ? 0
      : screen === "domain"
        ? 1
        : screen === "account"
          ? 2
          : -1,
  );
  const setupSteps = $derived(step >= 0 && (!roles || !domains.length));
  const sidebar = $derived(setupSteps || screen === "failed");
  // 화면을 바꾸면 본문 스크롤을 맨 위로 돌린다.
  let scroller = $state<HTMLDivElement>();
  $effect(() => {
    void screen;
    scroller?.scrollTo(0, 0);
  });
  const domainHeader = $derived(!!roles && !setupSteps && !!selected && domainTab !== null);
  // 로그인한 뒤의 모든 기능 화면은 같은 너비를 써서 화면을 옮겨도 제목 자리가 움직이지 않는다.
  const loadingScreen = $derived(screen === "loading" || busy || $pendingRequests > 0);
  const wide = $derived(!!roles && !setupSteps);
  // 넓은 배치로 짠 화면만 내용이 그 너비를 다 쓴다. 나머지 화면은 같은 자리에서 좁은 폭으로 놓인다.
  const full = $derived(domainHeader || ["mailbox", "overview", "domains", "queue", "audit", "security", "serverRules", "senderRules"].includes(screen));
</script>

{#snippet settingsMenu()}
  <Dropdown
    variant="quiet"
    --menu-medium-height="var(--tab-bar-surface-height)"
    options={themes.map(value => ({ value, name: t("theme_" + value) }))}
    selected={theme}
    label={t("theme")}
    change={(value) => theme = selectTheme(value)}
  >
    {#snippet optionIcon(option)}<StampMark small berry={option.value as Berry} />{/snippet}
  </Dropdown>
  <Dropdown
    variant="quiet"
    --menu-medium-height="var(--tab-bar-surface-height)"
    options={roles
      ? [{ value: "", name: t("automatic") }, ...names]
      : names}
    selected={roles ? (pref ?? "") : lang}
    label={t("language")}
    disabled={busy}
    change={(v) => act(() => language(v))}
  />
{/snippet}
{#if loadingScreen}<LoadingBar label={t("loading")} image={berryArt[theme].fruit}/>{/if}
<div class="shell" class:bare={!roles} inert={loadingScreen}>
  <div class="panel">
    <div class="scroll" bind:this={scroller}>
  {#if roles}
    {#if currentTitle || screen==="domainDetail"}<h1 class="sr-only">{screen==="domainDetail"?selected?.name:currentTitle}</h1>{/if}
    <NavBars
      brand={t("product")}
      berry={theme}
      items={navItems}
      current={railCurrent}
      label={t("mainMenu")}
      actions={railActions}
      actionsLabel={t("accountMenu")}
      moreLabel={t("moreMenu")}
      closeLabel={t("closeMenu")}
      sheetOnly={["spam", "backups", "security", "signOut"]}
      settings={settingsMenu}
      disabled={busy || composing}
      select={openRail}
    />
  {/if}
  {#if screen === "mailbox" && roles && !roles.server_admin}
    <div class="fill"><Mailbox {lang} {t} bind:folderId edit={v=>composing=v} expired={()=>{roles=null;go("login")}} /></div>
  {:else}
  <main class:single={!sidebar} class:domains-page={screen === "domains"}>
    {#if sidebar}<aside>
      {#if setupSteps}<strong>{t("serverSetup")}</strong>
      {:else}<strong>{t("product")}</strong>{/if}
      {#if setupSteps}<ol>
          {#each ["adminStep", "domainStep", "accountStep"] as key, i}<li
              aria-current={i === step ? "step" : undefined}
            >
              {t(key)}
            </li>{/each}
        </ol>{/if}
    </aside>{/if}
    <article aria-busy={busy} class:wide class:full>
      {#if domainHeader && selected && domainTab}<DomainHeader domain={selected} back={()=>act(()=>loadDomains())} hostname={selectedSummary?.mail_hostname ?? null}
          openWizard={screen === "domainDetail" && roles?.server_admin && selectedSummary ? ()=>wizard={domain:selectedSummary} : undefined}
          {t} disabled={busy}/>{/if}
      {#snippet credentialForm()}
      <form
        onsubmit={(e) => {
          e.preventDefault();
          void act(submit);
        }}
      >
        {#if screen === "login" || screen === "setup"}
          {#if screen === "setup" && promptForToken}
            <Field label={t("initialSetupToken")} type="password" autocomplete="off" bind:value={setupToken} disabled={busy}/>
          {/if}
          <Field
            label={t("username")}
            bind:value={login}
            autocomplete="username"
            disabled={busy}
          />
          <Password
            label={t("password")}
            show={t("showPassword")}
            hide={t("hidePassword")}
            bind:value={password}
            autocomplete={screen === "setup"
              ? "new-password"
              : "current-password"}
            disabled={busy}
          />
          {#if screen === "login" && showLoginCode}
            <Field label={t("factorCode")} inputmode="numeric" autocomplete="one-time-code" bind:value={loginCode} disabled={busy}/>
          {/if}
        {:else if screen === "domain"}<DomainNameField label={t("domainName")} bind:value={name} disabled={busy}/>
        {:else}<Field
            label={t("localPart")}
            suffixText={selected ? "@" + selected.name : undefined}
            bind:value={name}
            disabled={busy}
          />
          {#if screen === "account"}<Password
              label={t("password")}
              show={t("showPassword")}
              hide={t("hidePassword")}
              bind:value={newPassword}
              autocomplete="new-password"
              disabled={busy}
            />{/if}
        {/if}
        {#if screen === "login"}
          <Button type="submit" size="large" width="fill" disabled={busy}>{t(busy ? "loading" : "signIn")}</Button>
          {#if !showLoginCode}<Button variant="plain" disabled={busy} onclick={() => showLoginCode = true}>{t("factorUse")}</Button>{/if}
        {:else}
        <div class="actions">
          <Button type="submit" disabled={busy}>
            {t(
              busy
                ? "loading"
                : screen === "setup"
                  ? "createAdmin"
                  : screen === "domain"
                    ? "domainStep"
                    : "accountStep",
            )}
          </Button>
          {#if screen === "account" && selected}<Button
              variant="secondary"
              disabled={busy}
              onclick={() => act(() => loadAccounts(selected!))}
            >
              {t("back")}
            </Button>
          {:else if screen === "domain"}<Button
              variant="secondary"
              disabled={busy}
              onclick={() => act(() => loadDomains())}
            >
              {t("back")}
            </Button>{/if}
        </div>
        {/if}
      </form>
      {/snippet}
      {#snippet pageContent()}
      {#if screen === "loading"}<!-- The shared loading indicator is shown while the request is pending. -->
      {:else if screen === "failed"}<PageTitle title={t("product")}/>
        <Button disabled={busy} onclick={() => act(initialize)}>
          {t("retry")}
        </Button>
      {:else if screen === "login"}
        <AuthPanel brand={t("product")} berry={theme} title={t("signIn")} description={t("loginHelp")}
          notice={passwordChanged ? t("securityChanged") : undefined} error={error ? t(error) : undefined}>
          {@render credentialForm()}
        </AuthPanel>
      {:else if screen === "setup" || screen === "domain" || screen === "account"}
        <PageTitle title={t(
            screen === "setup"
              ? "adminStep"
              : screen === "domain"
                ? "domainStep"
                : "accountStep",
          )}/>
        <p>
          {screen === "account"
            ? selected?.name
            : t(screen === "setup" ? "adminHelp" : "domainHelp")}
        </p>
        {@render credentialForm()}
      {:else if screen === "domains"}<div class="stack" class:domains-empty={!domains.length}>
          <PageTitle title={t("domains")}/>
          {#if !domains.length}<p class="empty-domain-message">{t("emptyDomains")}</p>{/if}
          {#if domains.length}<DomainList {domains} {lang} {t} disabled={busy}
            open={d=>{ selected = d; error = ""; screen = "domainDetail"; }}/>{/if}
          {#if roles?.server_admin}<div class="domain-register">
            <Button disabled={busy} onclick={() => wizard={domain:null}}>{t("domainStep")}</Button>
          </div>{/if}
          {#if next}<div class="actions">
            <Button
                disabled={busy}
                variant="secondary"
                onclick={() => act(() => loadDomains(true))}
              >
                {t("loadMore")}
              </Button>
          </div>{/if}
        </div>
      {:else if screen==="domainDetail" && selectedSummary}
        <DomainOverview bind:domain={domains[selectedIndex]} serverAdmin={!!roles?.server_admin} {lang} {t} {busy} {act}
          refresh={() => loadDomains()}>
          {#key selectedSummary.id}
            {@const domain = selectedSummary}
            {@const base = "domains/"+domain.id}
            <DomainSection id="accounts" load={()=>readAccounts(domain.id)} {t}>
              {#snippet children(initial)}
                <DomainAccounts {domain} {initial} {lang} {t} {act} {busy}
                  changed={async()=>{
                    directoryRevision++;
                    const latest = await api<Page<DomainSummary>>("domains?after="+(domain.id-1));
                    const updated = latest.items.find(item=>item.id===domain.id);
                    if (updated) Object.assign(domain,updated);
                  }}
                  onDisabled={async()=>{if (!roles?.server_admin) roles=await api("session");}}/>
              {/snippet}
            </DomainSection>
            {#if roles?.server_admin}
              <DomainSection id="limits" load={()=>api<Usage>(base+"/quota")} {t}>
                {#snippet children(usage)}
                  <Limits initial={{endpoint:base+"/quota",name:domain.name,domain:true,usage}} {usage} {lang} {t} {act} {busy}/>
                {/snippet}
              </DomainSection>
              <DomainSection id="admins" load={()=>readAdmins(domain.id)} {t}>
                {#snippet children(initial)}<Administrators {domain} {initial} {t} {act} {busy}/>{/snippet}
              </DomainSection>
            {/if}
            {#key directoryRevision}<DomainSection id="aliases" load={()=>readAliasDirectory(domain.id)} {t}>
              {#snippet children(initial)}<Aliases {domain} {initial} {t} {act} {busy}/>{/snippet}
            </DomainSection>{/key}
            <DomainSection id="traffic" load={()=>Promise.all([api<DailyTraffic[]>(base+"/traffic"),api<MonthlyUsage[]>(base+"/forwarding-usage")])} {t}>
              {#snippet children(data, refresh)}
                <TrafficPanel days={data[0]} {lang} {t}>
                  {#snippet actions()}<Button variant="secondary" disabled={busy} onclick={refresh}>{t("refreshMail")}</Button>{/snippet}
                </TrafficPanel>
                <MonthlyForwarding months={data[1]} {lang} {t}/>
              {/snippet}
            </DomainSection>
            <DomainSection id="rules" load={()=>Promise.all([readRules(domain.id),api<number|null>(thresholdPath(domain.id))])} {t}>
              {#snippet children(data)}<SenderRules server={false} {domain} initial={data[0]} threshold={data[1]} {t} {act} {busy}/>{/snippet}
            </DomainSection>
            <DomainSection id="dns" load={()=>api<DnsPlan>(base+"/dns")} {t}>
              {#snippet children(initial)}<DnsConfiguration serverAdmin={!!roles?.server_admin} domainId={domain.id} updated={plan=>{domain.mail_hostname=plan.settings?.hostname ?? null; domain.ownership_verified_at=plan.ownership?.verified_at ?? null;}} {initial} {lang} {t} {act} {busy}/>{/snippet}
            </DomainSection>
          {/key}
        </DomainOverview>
      {:else if screen==="domainTraffic" && selected}
        <div class="stack">
          <PageTitle title={selected.name}/>
          <TrafficPanel days={trafficDays} {lang} {t}>
            {#snippet actions()}
              <Button variant="secondary" disabled={busy} onclick={()=>selected && act(()=>loadTraffic(selected!))}>{t("refreshMail")}</Button>
              <Button variant="plain" disabled={busy} onclick={backToDomain}>{t("back")}</Button>
            {/snippet}
          </TrafficPanel>
          <MonthlyForwarding months={forwardingMonths} {lang} {t}/>
        </div>
      {:else if screen==="limits" && limitsView}
        <Limits initial={limitsView} bind:usage={limitsView.usage} {lang} {t} {busy} {act} back={()=>limitsView!.domain ? backToDomain() : go("accounts")}/>
      {:else if (screen==="senderRules" || screen==="serverRules") && rulePage}
        <SenderRules server={screen==="serverRules"} domain={selected} initial={rulePage} threshold={ruleThreshold} {t} {act} {busy} back={screen==="serverRules" ? undefined : ()=>selected ? backToDomain() : go("mailbox")}/>
      {:else if screen==="administrators" && selected && adminPage && roles?.server_admin}
        <Administrators domain={selected} initial={adminPage} {t} {act} {busy} back={backToDomain}/>
      {:else if screen==="aliases" && selected && aliasDirectory}
        <Aliases domain={selected} initial={aliasDirectory} {t} {act} {busy} back={backToDomain}/>
      {:else if screen==="security" && roles}
        <AccountSecurity mailbox={!roles.server_admin} {lang} {t} {busy} {act} signedOut={afterPasswordChange} signOut={()=>act(logout)}/>
      {:else if screen==="audit" && roles?.server_admin && auditPage}
        <AuditLog initial={auditPage} {lang} {t} {act} {busy}/>
      {:else if screen==="mailbox" && roles?.server_admin}
        <AdminMailbox bind:this={adminMailbox} {t} {lang}/>
      {:else if screen==="overview" && roles?.server_admin}
        <Overview {t} {lang} expired={()=>{roles=null;go("login")}} queue={()=>act(loadQueue)} {busy}/>
      {:else if screen==="backups" && roles?.server_admin}
        <Backups {t} {lang} {busy} expired={()=>{roles=null;go("login")}}/>
      {:else if screen==="queue" && roles?.server_admin && queuePage}
        <MailQueue initial={queuePage} {t} {lang} {busy} {act}/>
      {:else if screen==="dns" && selected && dnsPlan}
        <DnsConfiguration serverAdmin={!!roles?.server_admin} {lang} initial={dnsPlan} domainId={selected.id} {t} {act} {busy} back={backToDomain}/>
      {:else if screen === "accounts" && selected}<div class="stack">
          <PageTitle icon="accounts" title={t("accounts")}/>
          {#if !selected.active}<p>{t("domainAccountsDisabled")}</p>{/if}
          {#if accounts.length}<ul class="account-list">
              {#each accounts as a, i (a.id)}<AccountRow refresh={()=>loadAccounts(selected!)} bind:account={accounts[i]} {t} {busy} {act}
                limits={()=>act(()=>loadLimits("accounts",a.id,a.address))}
                onDisabled={async () => { if (!roles?.server_admin) roles = await api("session"); }}/>{/each}
            </ul>{:else}<p>{t("emptyAccounts")}</p>{/if}
          <div class="actions">
            {#if next}<Button
                disabled={busy}
                variant="secondary"
                onclick={() => act(() => loadAccounts(selected!, true))}
              >
                {t("loadMore")}
              </Button>{/if}
            <Button disabled={busy} onclick={() => go("account")}>
              {t("accountStep")}
            </Button><Button
              variant="secondary"
              disabled={busy}
              onclick={backToDomain}
            >
              {t("back")}
            </Button>
          </div>
        </div>
      {/if}
      {/snippet}
      {#if domainHeader && domainTab !== "overview"}
        <Card>{@render pageContent()}</Card>
      {:else}
        {@render pageContent()}
      {/if}
      {#if error && screen !== "login"}<p class="error" role="alert">{t(error)}</p>{/if}
    </article>
  </main>
  {/if}
      {#if !roles}<div class="toolbar">{@render settingsMenu()}</div>{/if}
    </div>
  </div>
</div>

{#if wizard && roles?.server_admin}<DomainWizard initial={wizard.domain} {t} close={changed=>{wizard=null;if(changed)void act(()=>loadDomains())}}/>{/if}
