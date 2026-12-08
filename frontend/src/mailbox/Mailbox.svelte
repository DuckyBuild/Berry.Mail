<script lang="ts">
  import { dayBoundary, flagFilters, type FlagSelection } from "./search";
  import { onMount } from "svelte";
  import { api, ApiError } from "../services/api";
  import TextArea from "../design/DesignTextArea.svelte";
  import ClientSettings, { type Destination, type Settings } from "./ClientSettings.svelte";
  import MailBodyFrame from "./MailBodyFrame.svelte";
  import Composer from "./Composer.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import Row from "../design/DesignListRow.svelte";
  import Button from "../design/DesignButton.svelte";
  import ChipNav from "../design/Widgets/ChipNav.svelte";
  let {
    lang,
    t,
    folderId = $bindable<number | undefined>(),
    expired,
    edit,
  }: {
    lang: string;
    t: (key: string) => string;
    folderId?: number;
    expired: () => void;
    edit: (open: boolean) => void;
  } = $props();
  type Attachment = { id: number; name: string };
  let attachments = $state<Attachment[]>([]);
  type Folder = { id: number; name: string; unread: number; messages: number };
  type Message = {
    uid: number;
    flags: number;
    subject: string | null;
    from_name: string | null;
    from_address: string | null;
    internal_date: number;
  };
  type DmarcCheck = { status: string; domain: string | null; policy: string | null };
  type SpfCheck = { identity: "helo" | "mail_from"; domain: string | null; status: string };
  type DkimCheck = { status: string; domain: string | null };
  type Page = { items: Message[]; next: number | null };
  let folders = $state<Folder[]>([]),
    folder = $state<Folder | null>(null),
    items = $state<Message[]>([]),
    next = $state<number | null>(null);
  let selected = $state<Message | null>(null),
    dkim = $state<DkimCheck[] | null>(null),
    dmarc = $state<DmarcCheck | null>(null),
    spf = $state<SpfCheck | null>(null),
    text = $state<string | null>(null),
    html = $state<string | null>(null),
    linkWarnings = $state<[string, string][]>([]),
    hasImages = $state(false),
    showImages = $state(false),
    formatted = $state(false),
    busy = $state(false),
    error = $state("");
  let pane = $state<"folders" | "list" | "preview">("list");
  let folderEditor = $state<"create" | "rename" | null>(null),
    name = $state(""),
    destination = $state("");
  const emptyFilters = () => ({ query: "", sender: "", recipient: "", start: "", end: "", read: "", starred: "", answered: "", draft: "", deleted: "" });
  let filters = $state(emptyFilters()), filtersOpen = $state(false);
  type Search = FlagSelection & {query: string; sender: string; recipient: string; since?: number; before?: number};
  let applied = $state<Search | null>(null);
  let visibleItems = $derived(items.filter((m) =>
    flagFilters.every(({key, bit}) => applied?.[key] === undefined || Boolean(m.flags & bit) === applied[key])
  ));
  async function applySearch() {
    if (!folder) return;
    const since = dayBoundary(filters.start);
    const before = dayBoundary(filters.end, true);
    if ((since !== undefined && !Number.isFinite(since)) ||
        (before !== undefined && !Number.isFinite(before)) ||
        (since !== undefined && before !== undefined && since >= before)) {
      error = "searchDateOrder";
      return;
    }
    const query = filters.query.trim();
    const sender = filters.sender.trim();
    const recipient = filters.recipient.trim();
    const flags: FlagSelection = {};
    for (const {key} of flagFilters) {
      if (filters[key]) flags[key] = filters[key] === "yes";
    }
    applied = query || sender || recipient || filters.start || filters.end || Object.keys(flags).length
      ? {query, sender, recipient, since, before, ...flags}
      : null;
    await list(folder);
  }
  let path = $derived("mail/folders/" + folder?.id + "/messages");
  const defaults = ["Inbox", "Sent", "Drafts", "Archive", "Spam", "Trash"];
  const folderName = (name: string) =>
    defaults.includes(name) ? t("folder" + name) : name;
  async function act(fn: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = "";
    try {
      await fn();
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) expired();
      else error = e instanceof ApiError ? e.code : "network";
    } finally {
      busy = false;
    }
  }
  async function list(f: Folder, more = false) {
    if (folder?.id !== f.id || folder.name !== f.name) folderEditor = null;
    if (folder?.id !== f.id) {
      filters = emptyFilters();
      applied = null;
      filtersOpen = false;
    }
    if (!more) {
      destination = "";
      folder = f;
      folderId = f.id;
      items = [];
      next = null;
      selected = null;
      text = null;
      pane = "list";
    }
    const base = "mail/folders/" + f.id + "/messages";
    const cursor = more ? "?after=" + next : "";
    const page = applied
      ? await api<Page>(base + "/search" + cursor, "POST", applied)
      : await api<Page>(base + cursor);
    items = more ? [...items, ...page.items] : page.items;
    next = page.next;
    if (!more && !applied && f.name === "Drafts") await loadDrafts();
  }
  async function refresh() {
    const rows = await api<Folder[]>("mail/folders");
    folders = rows;
    const target =
      folders.find((f) => f.id === (folder?.id ?? folderId)) ??
      folders.find((f) => f.name === "Inbox") ??
      folders[0];
    if (target) await list(target);
  }
  async function flag(m: Message, flag: "read" | "flagged", enabled: boolean) {
    await api(path + "/" + m.uid + "/flags", "PUT", { flag, enabled });
    const mask = flag === "read" ? 1 : 4;
    if (flag === "read" && folder && Boolean(m.flags & 1) !== enabled)
      folder.unread += enabled ? -1 : 1;
    m.flags = enabled ? m.flags | mask : m.flags & ~mask;
  }
  async function openMessage(m: Message) {
    attachments = [];
    selected = m;
    dkim = null;
    dmarc = null;
    spf = null;
    html = null;
    linkWarnings = [];
    hasImages = false;
    showImages = false;
    formatted = false;
    text = null;
    pane = "preview";
    const body = await api<{ text: string | null; html: string | null; has_external_images: boolean; link_warnings: [string, string][]; dkim: DkimCheck[] | null; spf: SpfCheck | null; dmarc: DmarcCheck | null }>(path + "/" + m.uid);
    dkim = body.dkim;
    spf = body.spf;
    dmarc = body.dmarc;
    text = body.text;
    html = body.html;
    hasImages = body.has_external_images;
    linkWarnings = body.link_warnings;
    if (!(m.flags & 1)) await flag(m, "read", true);
    attachments = await api<Attachment[]>(path + "/" + m.uid + "/attachments");
  }
  function beginFolderEdit(mode: "create" | "rename") {
    name = mode === "rename" ? folder?.name ?? "" : "";
    folderEditor = mode;
  }
  async function saveFolder() {
    let id: number;
    if (folderEditor === "rename" && folder) {
      id = folder.id;
      await api("mail/folders/" + id, "PUT", {previous: folder.name, name});
    } else {
      const result = await api<{ id: number }>("mail/folders", "POST", { name });
      id = result.id;
    }
    folders = await api<Folder[]>("mail/folders");
    folderEditor = null;
    name = "";
    const f = folders.find((f) => f.id === id);
    if (f) await list(f);
  }
  async function deleteFolder() {
    if (!folder || !window.confirm(t("confirmFolderDelete").replace("{name}", () => folder!.name))) return;
    await api("mail/folders/" + folder.id, "DELETE", {name: folder.name});
    await refresh();
  }
  async function deletePermanently() {
    if (!selected || !window.confirm(t("confirmPermanentDelete"))) return;
    await api(path + "/" + selected.uid, "DELETE");
    await refresh();
  }
  async function fileMessage(action: "archive" | "trash" | "classification") {
    if (!selected) return;
    await api(path + "/" + selected.uid + "/" + action, "POST",
      action === "classification" ? {spam: folder?.name !== "Spam"} : undefined);
    await refresh();
  }
  async function transfer(operation: "move" | "copy") {
    if (!folder || !selected || !destination) return;
    await api(path + "/" + selected.uid + "/transfer", "POST", {
      destination: Number(destination),
      operation,
    });
    await refresh();
  }
  type Draft = {
    attachments: { id: number; name: string; bytes: number }[];
    id: number;
    revision: number;
    content: {
      from?: string;
      to: string;
      cc: string;
      bcc: string;
      subject: string;
      markdown: string;
      plain_text: boolean;
      references: string[];
    };
  };
  let draft = $state<Draft | null>(null),
    savedDrafts = $state<{ id: number; subject: string }[]>([]),
    draftNext = $state<number | null>(null),
    notice = $state("");
  async function loadDrafts(more = false) {
    const page = await api<{
      items: { id: number; subject: string }[];
      next: number | null;
    }>("mail/drafts" + (more ? "?after=" + draftNext : ""));
    savedDrafts = more ? [...savedDrafts, ...page.items] : page.items;
    draftNext = page.next;
  }
  async function compose(id?: number) {
    openDraft(
      id
        ? await api<Draft>("mail/drafts/" + id)
        : await api<Draft>("mail/compose", "POST"),
    );
  }
  async function reply(all: boolean) {
    if (selected)
      openDraft(
        await api<Draft>(path + "/" + selected.uid + "/reply", "POST", { all }),
      );
  }
  async function copyImapDraft() {
    if (selected) openDraft(await api<Draft>(path + "/" + selected.uid + "/draft-copy", "POST"));
  }
  async function forward(includeFiles = false) {
    if (selected)
      openDraft(
        await api<Draft>(path + "/" + selected.uid + "/forward" + (includeFiles ? "?attachments=true" : ""), "POST"),
      );
  }
  function openDraft(result: Draft) {
    draft = result;
    edit(true);
    notice = "";
  }
  let clientSettings = $state<Settings | null>(null);
  let forwardDestination = $state<Destination>({enabled:false,verified:null,pending:null,expires_at:null});
  async function openClientSettings() {
    [clientSettings,forwardDestination] = await Promise.all([api<Settings>("mail/client-settings"),api<Destination>("mail/forward-destination")]);
    edit(true);
  }
  let signatureOpen = $state(false),
    originalSignature = "",
    signature = $state("");
  async function openSignature() {
    const result = await api<{ markdown: string }>("preferences/signature");
    originalSignature = result.markdown;
    signature = result.markdown;
    signatureOpen = true;
    edit(true);
    notice = "";
  }
  function closeSignature() {
    signatureOpen = false;
    edit(false);
    error = "";
  }
  async function saveSignature() {
    if (new TextEncoder().encode(signature).length > 8192) {
      error = "signatureTooLong";
      return;
    }
    await api("preferences/signature", "PUT", {
      previous: originalSignature,
      markdown: signature,
    });
    closeSignature();
    notice = "signatureSaved";
  }
  function closeEditor(sent: boolean | null) {
    draft = null;
    edit(false);
    notice = sent === null ? "" : sent ? "mailSubmitted" : "draftSaved";
    void act(refresh);
  }
  onMount(() => {
    void act(refresh);
  });
</script>

{#if clientSettings}
  <ClientSettings
    {lang} settings={clientSettings} bind:destination={forwardDestination} {busy} {act} {error}
    {t}
    close={() => {
      clientSettings = null;
      edit(false);
    }}
  />
{:else if signatureOpen}
  <section class="signature">
    <h1>{t("signature")}</h1>
    <TextArea
      label={t("signatureBody")}
      rows={6}
      bind:value={signature}
      disabled={busy}
    />
    <div class="actions">
      <Button disabled={busy} onclick={() => act(saveSignature)}
        >{t("saveSignature")}</Button
      >
      <Button variant="secondary" disabled={busy} onclick={closeSignature}
        >{t("cancelSignature")}</Button
      >
    </div>
    {#if error}<p role="alert">{t(error)}</p>{/if}
  </section>
{:else if draft}<Composer {draft} {t} close={closeEditor} />{:else}
  {#if notice}<p role="status">{t(notice)}</p>{/if}
  <div class="mail" data-pane={pane} aria-busy={busy}>
    <nav aria-label={t("mailbox")}>
      <h2>{t("mailbox")}</h2>
      {#each folders as f (f.id)}<Row
          disabled={busy}
          selected={folder?.id === f.id}
          onclick={() => act(() => list(f))}
        >
          {folderName(f.name)}
          {#if f.unread}<small>({f.unread.toLocaleString(lang)})</small>{/if}
        </Row>{/each}
      {#if folderEditor}
        <Button disabled={busy} variant="plain" onclick={() => folderEditor = null}>{t("back")}</Button>
        <form onsubmit={(event) => {event.preventDefault(); void act(saveFolder);}}>
          <Field bind:value={name} label={t("folderName")} disabled={busy} />
          <Button type="submit" disabled={busy || !name.trim() || (folderEditor === "rename" && name === folder?.name)}>
            {t(folderEditor === "rename" ? "renameFolder" : "createFolder")}
          </Button>
        </form>
      {:else}
        <Button disabled={busy} variant="plain" onclick={() => beginFolderEdit("create")}>{t("createFolder")}</Button>
        {#if folder && !defaults.includes(folder.name)}
          <Button disabled={busy} variant="plain" onclick={() => beginFolderEdit("rename")}>{t("renameFolder")}</Button>
          <Button disabled={busy} variant="plain" onclick={() => act(deleteFolder)}>{t("deleteFolder")}</Button>
        {/if}
      {/if}
      <Button
        disabled={busy}
        variant="plain"
        onclick={() => act(openClientSettings)}>{t("clientSettings")}</Button
      >
      <Button disabled={busy} variant="plain" onclick={() => act(openSignature)}
        >{t("signature")}</Button
      >
    </nav>
    <section class="list">
      <div class="head">
        <h1>{folder ? folderName(folder.name) : t("mailbox")}</h1>
        <Button variant="plain" disabled={busy} onclick={() => act(refresh)}
          >{t("refreshMail")}</Button
        >
        <!-- 폴더 관리(만들기·이름 바꾸기·삭제, 앱 설정, 서명)는 '메일함' 칸에 있다. -->
        <Button variant="plain" onclick={() => (pane = "folders")}
          >{t("mailbox")}</Button
        >
        <!-- 넓은 화면에서는 머리 줄 끝, 좁은 화면에서는 탭 막대 위에 떠 있다. -->
        <div class="compose">
          <Button disabled={busy} onclick={() => act(() => compose())}
            >{t("compose")}</Button
          >
        </div>
      </div>
      <div class="chips">
        <ChipNav
          label={t("mailbox")}
          items={folders.map((f) => ({ id: String(f.id), text: folderName(f.name) + (f.unread ? ` (${f.unread.toLocaleString(lang)})` : "") }))}
          current={folder ? String(folder.id) : null}
          disabled={busy}
          select={(id) => { const f = folders.find((item) => String(item.id) === id); if (f) void act(() => list(f)); }}
        />
      </div>
      {#if folder}
        <form onsubmit={(event) => {
          event.preventDefault();
          void act(applySearch);
        }}>
          <div class="query">
            <Field label={t("searchFolder")} bind:value={filters.query} required={false} disabled={busy} />
            <Button variant="secondary" size="large" disabled={busy} expanded={filtersOpen} onclick={() => filtersOpen = !filtersOpen}>{t("searchFilters")}</Button>
            <Button type="submit" variant="secondary" size="large" disabled={busy}>{t("searchMail")}</Button>
          </div>
          {#if filtersOpen}
            <Field label={t("searchSender")} bind:value={filters.sender} required={false} disabled={busy} />
            <Field label={t("searchRecipient")} bind:value={filters.recipient} required={false} disabled={busy} />
            <Field label={t("searchStart")} type="date" bind:value={filters.start} required={false} disabled={busy} />
            <Field label={t("searchEnd")} type="date" bind:value={filters.end} required={false} disabled={busy} />
            {#each flagFilters as flag (flag.key)}
              <Dropdown label={t(flag.label)} selected={filters[flag.key]} change={(v) => filters[flag.key] = v} disabled={busy}
                options={[{value:"", name:t(flag.any)},{value:"yes", name:t(flag.yes)},{value:"no", name:t(flag.no)}]} />
            {/each}
          {/if}
          {#if applied}
            <Button variant="plain" disabled={busy} onclick={() => act(async () => { filters = emptyFilters(); await applySearch(); })}>{t("clearSearch")}</Button>
          {/if}
        </form>
      {/if}
      {#if folder?.name === "Drafts" && !applied}
        {#each savedDrafts as d (d.id)}<Row
            disabled={busy}
            onclick={() => act(() => compose(d.id))}
            >{d.subject || t("noSubject")}</Row
          >{/each}
        {#if draftNext}<Button
            variant="secondary"
            disabled={busy}
            onclick={() => act(() => loadDrafts(true))}>{t("loadMore")}</Button
          >{/if}
      {/if}
      {#if !busy && !error && !visibleItems.length && !next && !(folder?.name === "Drafts" && !applied && savedDrafts.length)}<p
        >
          {t(applied ? "noMailMatches" : "emptyFolder")}
        </p>{/if}
      {#each visibleItems as m (m.uid)}
        <Row
          selected={selected?.uid === m.uid}
          disabled={busy}
          onclick={() => act(() => openMessage(m))}
        >
          <small
            >{m.from_name ?? m.from_address ?? t("unknownSender")} · {new Date(
              m.internal_date * 1000,
            ).toLocaleDateString(lang)}</small
          >
          <strong>{m.subject || t("noSubject")}</strong>
          <small
            >{t(m.flags & 1 ? "readMail" : "unreadMail")}{m.flags & 4
              ? " · " + t("flaggedMail")
              : ""}</small
          >
        </Row>
      {/each}
      {#if next && folder}<Button
          variant="secondary"
          disabled={busy}
          onclick={() => act(() => list(folder!, true))}>{t("loadMore")}</Button
        >{/if}
    </section>
    <section class="preview" aria-label={t("message")}>
      <div class="back">
        <Button variant="plain" onclick={() => (pane = "list")}
          >{t("back")}</Button
        >
      </div>
      {#if selected}
        <h2>{selected.subject || t("noSubject")}</h2>
        <p>
          {selected.from_name ?? ""}
          {selected.from_address ?? t("unknownSender")}
        </p>
        <small
          >{new Date(selected.internal_date * 1000).toLocaleString(lang)}</small
        >
        {#if dmarc}
          <details>
            <summary>{t("inboundDmarcTitle")}</summary>
            <p>{dmarc.domain ? dmarc.domain + " · " : ""}{t("inboundDmarc_" + dmarc.status)}</p>
            {#if dmarc.policy}<p>{t("inboundDmarcPolicy")} · {dmarc.policy}</p>{/if}
          </details>
        {/if}
        {#if spf}
          <details>
            <summary>{t("inboundSpfTitle")}</summary>
            <p>{t("inboundSpf_" + spf.identity)}{spf.domain ? " · " + spf.domain : ""}</p>
            <p>{t("inboundSpf_" + spf.status)}</p>
          </details>
        {/if}
        {#if dkim}
          <details>
            <summary>{t("dkimSignatures")}</summary>
            {#each dkim as check}
              <p>{check.domain ? check.domain + " · " : ""}{t("inboundDkim_" + check.status)}</p>
            {:else}
              <p>{t("inboundDkimUnsigned")}</p>
            {/each}
          </details>
        {/if}
        {#if attachments.length}
          <section aria-label={t("attachments")}>
            <h3>{t("attachments")}</h3>
            <ul>
              {#each attachments as part}<li>
                  <a
                    href={"/api/" +
                      path +
                      "/" +
                      selected.uid +
                      "/attachments/" +
                      part.id}
                    download={part.name}>{part.name}</a
                  >
                </li>{/each}
            </ul>
          </section>
        {/if}
        {#if linkWarnings.length}
          <section aria-label={t("linkHostWarning")}>
            <h3>{t("linkHostWarning")}</h3>
            <ul>
              {#each linkWarnings as [shown, actual]}
                <li>{t("linkShownHost")} <bdi>{shown}</bdi> · {t("linkTargetHost")} <bdi>{actual}</bdi></li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if html}
          <Button variant="secondary" onclick={() => (formatted = !formatted)}>
            {t(formatted ? "showTextBody" : "showFormattedBody")}
          </Button>
        {/if}
        {#if formatted && html && hasImages}
          {#if !showImages}<p>{t("externalImagePrivacy")}</p>{/if}
          <Button variant="secondary" onclick={() => (showImages = !showImages)}>
            {t(showImages ? "hideExternalImages" : "loadExternalImages")}
          </Button>
        {/if}
        {#if formatted && html}<MailBodyFrame title={t("formattedBody")} {html}
          imageView={showImages ? "/api/" + path + "/" + selected.uid + "/image-view" : undefined} />
        {:else if text !== null}<div class="body">
            {text}
          </div>{:else if !busy && !error}<p>{t("previewUnavailable")}</p>{/if}
        <div class="actions">
          {#if folder?.name === "Drafts"}
            <Button variant="secondary" disabled={busy} onclick={() => act(copyImapDraft)}>{t("editDraftCopy")}</Button>
          {/if}
          <Button
            variant="secondary"
            disabled={busy}
            onclick={() => act(() => reply(false))}>{t("replyMail")}</Button
          >
          <Button
            variant="secondary"
            disabled={busy}
            onclick={() => act(() => reply(true))}>{t("replyAllMail")}</Button
          >
          <Button
            variant="secondary"
            disabled={busy || text === null}
            onclick={() => act(() => forward())}>{t("forwardText")}</Button
          >
          {#if attachments.length}
            <Button variant="secondary" disabled={busy} onclick={() => act(() => forward(true))}>{t("forwardFiles")}</Button>
          {/if}
          <Button
            variant="secondary"
            disabled={busy}
            onclick={() =>
              act(() => flag(selected!, "read", !(selected!.flags & 1)))}
            >{t(selected.flags & 1 ? "markUnread" : "markRead")}</Button
          >
          <Button
            variant="secondary"
            disabled={busy}
            onclick={() =>
              act(() => flag(selected!, "flagged", !(selected!.flags & 4)))}
            >{t(selected.flags & 4 ? "unflag" : "flag")}</Button
          >
          <Button variant="secondary" disabled={busy} onclick={() => act(() => fileMessage("classification"))}>
            {t(folder?.name === "Spam" ? "notSpam" : "reportSpam")}
          </Button>
          {#if folder?.name !== "Archive"}
            <Button variant="secondary" disabled={busy} onclick={() => act(() => fileMessage("archive"))}>{t("archiveMessage")}</Button>
          {/if}
          {#if folder?.name !== "Trash"}
            <Button
              variant="secondary"
              disabled={busy}
              onclick={() => act(() => fileMessage("trash"))}>{t("moveToTrash")}</Button
            >
          {:else}
            <Button
              variant="secondary"
              disabled={busy}
              onclick={() => act(deletePermanently)}
              >{t("permanentDelete")}</Button
            >
          {/if}
          <Dropdown
            options={[
              { value: "", name: t("destination") },
              ...folders
                .filter((f) => f.id !== folder?.id)
                .map((f) => ({
                  value: String(f.id),
                  name: folderName(f.name),
                })),
            ]}
            selected={destination}
            label={t("destination")}
            disabled={busy}
            change={(v) => (destination = v)}
          />
          <Button
            variant="secondary"
            disabled={busy || !destination}
            onclick={() => act(() => transfer("move"))}>{t("moveMail")}</Button
          >
          <Button
            variant="secondary"
            disabled={busy || !destination}
            onclick={() => act(() => transfer("copy"))}>{t("copyMail")}</Button
          >
          <a
            href={"/api/" + path + "/" + selected.uid + "/original"}
            download="message.eml">{t("downloadMail")}</a
          >
        </div>
      {:else}<p>{t("selectMail")}</p>{/if}
    </section>
  </div>
  {#if busy}<p role="status">{t("loading")}</p>{/if}
  {#if error}<p role="alert">
      {t(error)}
      <Button variant="secondary" onclick={() => act(refresh)}
        >{t("retry")}</Button
      >
    </p>{/if}
{/if}

<style>
  .signature {
    display: grid;
    gap: var(--space-lg);
    padding: var(--space-xl);
  }
  /* 목록과 미리 보기 두 칸이다. 폴더는 목록 위 칩으로 고르고, '메일함' 칸(폴더 관리)은 열었을 때만 목록 자리에 보인다. */
  .mail {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
    overflow-wrap: anywhere;
  }
  .mail nav,
  .mail[data-pane="folders"] .list {
    display: none;
  }
  .mail[data-pane="folders"] nav {
    display: block;
  }
  nav,
  section {
    min-width: 0;
    padding: var(--space-lg);
  }
  nav {
    background: var(--color-surface);
  }
  section + section {
    border-inline-start: var(--size-border) solid var(--color-border);
  }
  h1,
  h2 {
    font-size: var(--text-title-size);
    margin: 0 0 var(--space-lg);
  }
  small,
  strong {
    display: block;
  }
  .body {
    white-space: pre-wrap;
    margin: var(--space-xl) 0;
    color: var(--color-text);
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-sm);
    min-width: 0;
    margin-bottom: var(--space-lg);
  }
  .head h1 {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .query {
    display: flex;
    align-items: flex-end;
    gap: var(--space-sm);
    min-width: 0;
  }
  .query > :global(.field) {
    flex: 1;
  }
  .query > :global(.DesignButton) {
    flex: none;
  }
  .chips {
    margin-bottom: var(--space-lg);
  }
  .back {
    display: none;
  }
  @media (max-width: 1023px) {
    .mail {
      grid-template-columns: minmax(0, 1fr);
    }
    .preview {
      display: none;
    }
    .mail[data-pane="preview"] .preview,
    .back {
      display: block;
    }
    .mail[data-pane="preview"] .list {
      display: none;
    }
  }
  @media (max-width: 599px) {
    .mail {
      display: block;
    }
    .mail nav,
    .mail .list,
    .mail .preview {
      display: none;
    }
    .mail[data-pane="folders"] nav,
    .mail[data-pane="list"] .list,
    .mail[data-pane="preview"] .preview {
      display: block;
    }
    .chips {
      margin: 0 calc(var(--space-lg) * -1) var(--space-lg);
      padding: 0 var(--space-lg);
    }
    /* 쓰기 단추는 목록 오른쪽 아래, 탭 막대 바로 위에 떠 있다. */
    .compose {
      position: fixed;
      z-index: 2;
      inset-inline-end: var(--space-lg);
      bottom: calc(var(--tab-bar-height, 0px) + var(--space-lg));
      margin: 0;
      border-radius: var(--button-radius);
      box-shadow: var(--shadow-mid);
    }
  }
</style>
