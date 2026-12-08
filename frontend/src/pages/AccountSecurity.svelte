<script lang="ts">
  import { onMount } from "svelte";
  import Button from "../design/DesignButton.svelte";
  import NewPasswordFields from "../design/Widgets/NewPasswordFields.svelte";
  import TextField from "../design/DesignTextField.svelte";
  import Password from "../design/DesignPasswordField.svelte";
  import Badge from "../design/DesignBadge.svelte";
  import Card from "../design/DesignCard.svelte";
  import Icon from "../design/DesignIcon.svelte";
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { api, ApiError, type Page } from "../services/api";
  type Session = {
    id: number;
    source: string;
    app_label?: string;
    created: number | null;
    expires: number;
    current: boolean;
  };
  type Login = {
    id: number;
    source: string;
    app_label?: string;
    occurred: number;
    success: boolean;
  };
  let {
    lang,
    t,
    busy,
    act,
    signedOut,
    signOut,
    mailbox,
  }: {
    mailbox: boolean;
    lang: string;
    t: (key: string) => string;
    busy: boolean;
    act: (fn: () => Promise<void>) => Promise<void>;
    signedOut: () => Promise<void>;
    /** 지금 이 브라우저의 세션을 끝낸다(로그아웃). */
    signOut: () => void;
  } = $props();
  let sessions = $state<Page<Session> | null>(null),
    history = $state<Page<Login> | null>(null),
    notice = $state("");
  let current = $state(""),
    replacement = $state(""),
    confirmation = $state("");
  type Resource = "sessions" | "login-history";
  let cursors = $state<Record<Resource, (number | null)[]>>({sessions:[null], "login-history":[null]});
  function read<T>(resource: string, cursor: number | null = null) {
    return api<Page<T>>(
      "preferences/" +
        resource +
        "?limit=10" +
        (cursor === null ? "" : "&after=" + cursor),
    );
  }
  const factorPath = "preferences/two-factor";
  let factorEnabled = $state<boolean | null>(null);
  let editingFactor = $state(false), factorSecret = $state(""), factorPassword = $state(""), factorCode = $state("");
  function closeFactor() {
    editingFactor = false;
    factorSecret = factorPassword = factorCode = "";
  }
  async function startFactor() {
    if (!factorEnabled) factorSecret = await api<string>(factorPath, "POST");
    editingFactor = true;
  }
  async function saveFactor() {
    await api(factorPath, "PUT", { password: factorPassword, secret: factorSecret || null, code: factorCode });
    closeFactor();
    await refresh();
  }
  const appPath = "preferences/app-passwords";
  let apps = $state<{ id: number; label: string; created: number }[]>([]);
  let label = $state(""), secret = $state("");
  async function readApps() {
    apps = await api<typeof apps>(appPath);
  }
  async function generate() {
    const result = await api<{password: string}>(appPath, "POST", { label });
    secret = result.password;
    label = "";
    await readApps();
  }
  async function removeApp(row: typeof apps[number]) {
    if (!window.confirm(t("appConfirm").replace("{label}", () => row.label))) return;
    await api(appPath + "/" + row.id, "DELETE");
    secret = "";
    await refresh();
  }
  async function refresh() {
    const [s, h, enabled] = await Promise.all([
      read<Session>("sessions"),
      read<Login>("login-history"),
      api<boolean>(factorPath),
      mailbox ? readApps() : Promise.resolve(),
    ]);
    factorEnabled = enabled;
    cursors = {sessions:[null], "login-history":[null]};
    sessions = s;
    history = h;
    notice = "";
  }
  async function showPage(resource:Resource, path:(number|null)[]) {
    const cursor = path[path.length-1];
    if (resource === "sessions") {
      const page = await read<Session>(resource,cursor);
      if (!page.items.length && path.length>1) return showPage(resource,path.slice(0,-1));
      sessions = page;
    } else {
      history = await read<Login>(resource,cursor);
    }
    cursors[resource] = path;
  }
  async function revoke(row: Session) {
    if (!window.confirm(t("securityConfirm").replace("{id}", String(row.id))))
      return;
    try {
      await api("preferences/sessions/" + row.id, "DELETE");
    } catch (e) {
      if (!(e instanceof ApiError && e.status === 404)) throw e;
    }
    await showPage("sessions",cursors.sessions);
    notice = "securityRevoked";
  }
  async function change() {
    if (replacement !== confirmation)
      throw new ApiError("securityMismatch", 400);
    await api("preferences/password", "PUT", {
      current_password: current,
      new_password: replacement,
    });
    current = replacement = confirmation = "";
    await signedOut();
  }
  function source(value: string) {
    return t(
      ["web", "imap", "smtp"].includes(value)
        ? "security_" + value
        : "security_unknown",
    );
  }
  const date = (unix: number) => new Date(unix * 1000).toLocaleString(lang, { dateStyle: "short", timeStyle: "short" });
  const factorId = $props.id();
  onMount(() => {
    void act(refresh);
  });
</script>
{#snippet pager(resource:Resource, next:number|null)}
  {@const path = cursors[resource]}
  {#if path.length > 1 || next !== null}
    <div class="more">
      <Button variant="secondary" size="small" icon="chevronLeft" label={t("queuePrevious")} disabled={busy || path.length===1}
        onclick={()=>act(()=>showPage(resource,path.slice(0,-1)))}/>
      <span aria-live="polite">{path.length.toLocaleString(lang)}</span>
      <Button variant="secondary" size="small" icon="chevronRight" label={t("queueNext")} disabled={busy || next===null}
        onclick={()=>act(()=>showPage(resource,[...path,next]))}/>
    </div>
  {/if}
{/snippet}


<div class="page">
  <PageTitle title={t("accountSecurity")}/>
  {#if notice}<div role="status">{t(notice)}</div>{/if}
  <!-- 넓은 화면은 같은 너비 두 칸이다. 왼쪽은 인증·세션·기록, 오른쪽은 비밀번호 변경. -->
  <div class="columns">
    <div class="stack">
      <Card>
        <section class="factor" aria-labelledby={factorId}>
          <div class="factor-row">
            <span class="tile"><Icon name="security" large /></span>
            <div class="text">
              <h2 id={factorId}>{t("factorTitle")}</h2>
              <span class="secondary">{t(factorEnabled ? "factorOn" : "factorSummary")}</span>
            </div>
            {#if factorEnabled !== null}
              <Badge tone={factorEnabled ? "success" : "warning"}>{t(factorEnabled ? "factorBadgeOn" : "factorBadgeOff")}</Badge>
              {#if !editingFactor}
                <Button variant={factorEnabled ? "secondary" : "primary"} onclick={() => act(startFactor)} disabled={busy}>{t(factorEnabled ? "factorTurnOff" : "factorSetUp")}</Button>
              {/if}
            {/if}
          </div>
          {#if editingFactor}
            {#if factorSecret}
              <p class="note">{t("factorSetup")}</p><code class="app-secret">{factorSecret}</code>
            {/if}
            <form onsubmit={(event) => { event.preventDefault(); void act(saveFactor); }}>
              <Password label={t("factorPassword")} show={t("showPassword")} hide={t("hidePassword")} bind:value={factorPassword} autocomplete="current-password" disabled={busy}/>
              <TextField label={t("factorCode")} inputmode="numeric" autocomplete="one-time-code" bind:value={factorCode} disabled={busy}/>
              <div class="actions end">
                <Button variant="plain" onclick={closeFactor} disabled={busy}>{t("cancelEdit")}</Button>
                <Button type="submit" disabled={busy || !factorPassword || !/^[0-9]{6}$/.test(factorCode)}>{t(factorEnabled ? "factorDisable" : "factorEnable")}</Button>
              </div>
            </form>
          {/if}
        </section>
      </Card>
      <Card icon="monitor" title={t("securitySessions")} flush>
        {#each sessions?.items ?? [] as row (row.id)}
          <div class="row item">
            <span class="device"><Icon name="monitor" large /></span>
            <div class="text">
              <strong>{source(row.source)} · {row.current ? t("securityThisBrowser") : "#" + row.id}</strong>
              {#if row.app_label}<span class="sub">{t("appLabel")} · <bdi>{row.app_label}</bdi></span>{/if}
              <span class="sub meta">{#if row.created !== null}<span>{t("securityStarted")} {date(row.created)}</span>{/if}<span>{t("securityExpires")} {date(row.expires)}</span></span>
            </div>
            {#if row.current}
              <Button variant="secondary" size="small" disabled={busy} onclick={signOut}>{t("signOut")}</Button>
            {:else}
              <Button variant="secondary" size="small" disabled={busy} onclick={() => act(() => revoke(row))}>{t("securityEnd")}</Button>
            {/if}
          </div>
        {/each}
        {#if sessions}{@render pager("sessions",sessions.next)}{/if}
      </Card>
      <Card icon="clock" title={t("securityHistory")} flush>
        {#if history && !history.items.length}<p class="empty">{t("securityNoHistory")}</p>{/if}
        {#each history?.items ?? [] as event (event.id)}
          <div class="row item event">
            <span class="dot" class:failed={!event.success} aria-hidden="true"></span>
            <div class="text">
              <span>{source(event.source)} · {t(event.success ? "securitySuccess" : "securityFailure")}</span>
              {#if event.app_label}<span class="sub">{t("appLabel")} · <bdi>{event.app_label}</bdi></span>{/if}
            </div>
            <time class="sub" datetime={new Date(event.occurred * 1000).toISOString()}>{date(event.occurred)}</time>
          </div>
        {/each}
        {#if history}{@render pager("login-history",history.next)}{/if}
      </Card>
      {#if mailbox}
        <Card icon="admins" title={t("appPasswords")}>
          <form class="inline" onsubmit={(event) => { event.preventDefault(); void act(generate); }}>
            <TextField label={t("appLabel")} bind:value={label} disabled={busy}/>
            <Button type="submit" disabled={busy || !label.trim() || !!secret}>{t("appGenerate")}</Button>
          </form>
          {#if secret}
            <p class="note">{t("appOnce")}</p>
            <code class="app-secret">{secret}</code>
            <div class="actions">
              <Button variant="secondary" onclick={() => act(async () => {
                try { await navigator.clipboard.writeText(secret); }
                catch { throw new ApiError("dnsCopyFailed", 0); }
              })}>{t("copyMail")}</Button>
              <Button variant="plain" onclick={() => secret = ""}>{t("appDone")}</Button>
            </div>
          {/if}
          {#if apps.length}
            <div class="list">
              {#each apps as row (row.id)}
                <div class="row app"><div class="text"><strong>{row.label}</strong><span class="sub">{date(row.created)}</span></div>
                  <Button variant="secondary" size="small" disabled={busy} onclick={() => act(() => removeApp(row))}>{t("appRevoke")}</Button>
                </div>
              {/each}
            </div>
          {/if}
        </Card>
      {/if}
    </div>
    <Card icon="security" title={t("securityPassword")} subtitle={t("securityPasswordHelp")}>
      <form
        onsubmit={(e) => {
          e.preventDefault();
          void act(change);
        }}
      >
        <Password
          label={t("securityOld")}
          show={t("showPassword")}
          hide={t("hidePassword")}
          bind:value={current}
          autocomplete="current-password"
          disabled={busy}
        />
        <NewPasswordFields {t} {busy} bind:replacement bind:confirmation />
        <div class="actions end">
          <Button
            type="submit"
            disabled={busy || !current || !replacement || !confirmation}
            >{t("securityPassword")}</Button
          >
        </div>
      </form>
    </Card>
  </div>
</div>

<style>
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    align-items: start;
    gap: var(--space-lg);
  }
  .columns > .stack {
    gap: var(--space-lg);
  }
  .app-secret {
    overflow-wrap: anywhere;
    font-family: var(--font-family-mono);
  }
  .note,
  .empty {
    margin: 0;
    word-break: keep-all;
  }
  .empty {
    padding: var(--space-lg) var(--space-xl);
  }
  .factor {
    display: grid;
    gap: var(--space-lg);
  }
  /* 2단계 인증은 한 줄: [아이콘][이름·설명][상태][동작]. */
  .factor-row {
    display: flex;
    align-items: center;
    gap: var(--space-lg);
  }
  .tile {
    display: grid;
    flex: none;
    place-items: center;
    width: calc(var(--space-xxl) + var(--space-sm));
    height: calc(var(--space-xxl) + var(--space-sm));
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-lg);
    background: var(--tint-berry);
    box-shadow: var(--glass-shadow-flat);
    color: var(--color-berry-ink);
  }
  h2 {
    margin: 0;
    font-size: var(--text-callout-size);
    line-height: var(--text-callout-line);
    font-weight: var(--text-overline-weight);
  }
  .secondary {
    color: var(--color-text-secondary);
    word-break: keep-all;
  }
  .sub {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .end {
    justify-content: flex-end;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--space-xs);
  }
  .meta > span:not(:last-child)::after {
    content: " ·";
  }
  /* 목록 줄은 카드 가장자리까지 구분선을 긋는다. */
  .item {
    flex-wrap: nowrap;
    gap: var(--space-md);
    padding: var(--space-md) var(--space-xl);
  }
  .item + .item {
    border-top: var(--size-border) solid var(--color-divider);
  }
  .text {
    display: grid;
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .device {
    display: grid;
    flex: none;
    color: var(--color-text-secondary);
  }
  .event time {
    flex: none;
    font-family: var(--font-family-mono);
  }
  .dot {
    flex: none;
    width: var(--space-sm);
    height: var(--space-sm);
    border-radius: var(--radius-full);
    background: var(--color-success);
  }
  .dot.failed {
    background: var(--color-danger);
  }
  .more {
    display:flex;
    align-items:center;
    justify-content:center;
    gap:var(--space-sm);
    padding: var(--space-md) var(--space-xl);
    border-top: var(--size-border) solid var(--color-divider);
  }
  .inline {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-sm);
  }
  .inline > :global(:first-child) {
    flex: 1 1 calc(var(--space-xxxl) * 4);
  }
  .list {
    display: grid;
  }
  .app {
    flex-wrap: nowrap;
    padding-block: var(--space-md);
  }
  .app + .app {
    border-top: var(--size-border) solid var(--color-divider);
  }
  @media (max-width: 1024px) {
    .columns {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  @media (max-width: 600px) {
    .factor-row {
      flex-wrap: wrap;
    }
    .factor-row .text {
      flex-basis: calc(100% - var(--space-xxl) - var(--space-sm) - var(--space-lg));
    }
    .item {
      padding-inline: var(--space-lg);
    }
    .event {
      flex-wrap: wrap;
    }
    .event time {
      flex-basis: 100%;
      padding-inline-start: calc(var(--space-sm) + var(--space-md));
    }
  }
</style>
