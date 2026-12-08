<script lang="ts">
  import PageTitle from "../design/Widgets/PageTitle.svelte";
  import { onDestroy, untrack } from "svelte";
  import { api, ApiError } from "../services/api";
  import { attachmentSelectionError } from "./attachmentSelection";
  import SenderPicker from "./SenderPicker.svelte";
  import MailBodyFrame from "./MailBodyFrame.svelte";
  import Button from "../design/DesignButton.svelte";
  import TextArea from "../design/DesignTextArea.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  let {
    draft,
    t,
    close,
  }: {
    draft: { attachments: FileInfo[]; id: number; revision: number; content: Content };
    t: (k: string) => string;
    close: (sent: boolean | null) => void;
  } = $props();
  type FileInfo = { id: number; name: string; bytes: number };
  type Content = {
    from?: string;
    to: string;
    cc: string;
    bcc: string;
    subject: string;
    markdown: string;
    plain_text: boolean;
    references: string[];
  };
  const initial = untrack(() => draft);
  let content = $state<Content>({ ...initial.content });
  let revision = $state(initial.revision);
  let attachments = $state<FileInfo[]>(initial.attachments);
  let picker: HTMLInputElement;
  async function changeFiles(files: File[] = [], remove?: number) {
    if (busy || (!files.length && remove === undefined)) return;
    attachmentError = attachmentSelectionError(attachments, files);
    if (attachmentError) {
      picker.value = "";
      return;
    }
    busy = true;
    error = "";
    try {
      try {
        await flush();
      } catch (e) {
        report(e);
        return;
      }
      const path = "mail/drafts/" + draft.id + "/attachments";
      const apply = (updated: {revision: number; attachments: FileInfo[]}) => {
        revision = updated.revision;
        attachments = updated.attachments;
      };
      if (remove !== undefined) apply(await api(path + "/" + remove, "DELETE", {revision}));
      for (const file of files) {
        const query = new URLSearchParams({name:file.name, revision:String(revision)});
        apply(await api(path + "?" + query, "POST",file));
      }
    } catch (e) {
      if (e instanceof ApiError && e.code === "draft_conflict") report(e);
      else attachmentError = e instanceof ApiError ? e.code : "network";
    } finally {
      busy = false;
      picker.value = "";
    }
  }
  let saved = $state(JSON.stringify(initial.content)),
    current = $derived(JSON.stringify(content)),
    dirty = $derived(current !== saved);
  let failedSnapshot = $state<string>();
  let error = $state(""),
    attachmentError = $state(""),
    busy = $state(false),
    saving = $state(false),
    alive = true;
  let active: Promise<void> | undefined,
    timer: ReturnType<typeof setTimeout> | undefined;
  let view = $state("split");
  let showPreview = $derived(!content.plain_text && view !== "editor");
  let showEditor = $derived(content.plain_text || view !== "preview");
  let preview = $state(""),
    previewError = $state(false);
  function report(e: unknown) {
    error = e instanceof ApiError ? e.code : "network";
  }
  async function flush() {
    while (active) await active;
    if (!dirty) return;
    const snapshot = current;
    saving = true;
    const request = api<{ revision: number }>(
      "mail/drafts/" + draft.id,
      "PUT",
      { revision, content: JSON.parse(snapshot) },
    ).then((result) => {
      revision = result.revision;
      saved = snapshot;
      if (failedSnapshot !== undefined) error = "";
      failedSnapshot = undefined;
    }).catch((cause) => {
      failedSnapshot = snapshot;
      throw cause;
    });
    active = request;
    try {
      await request;
    } finally {
      if (active === request) active = undefined;
      saving = false;
    }
  }
  $effect(() => {
    if (!dirty || busy || saving || current === failedSnapshot || error === "draft_conflict" || error === "draftCopyFilesChanged") return;
    timer = setTimeout(() => {
      void flush().catch(report);
    }, 650);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    if (!showPreview) return;
    const markdown = content.markdown;
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const result = await api<{ html: string }>("mail/preview", "POST", {
          markdown,
        });
        if (current) {
          preview = result.html;
          previewError = false;
        }
      } catch {
        if (current) previewError = true;
      }
    }, 350);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });
  onDestroy(() => {
    alive = false;
    clearTimeout(timer);
  });
  async function finish(send: boolean) {
    if (busy) return;
    busy = true;
    error = "";
    try {
      await flush();
      if (send)
        await api("mail/drafts/" + draft.id + "/send", "POST", { revision });
      if (alive) close(send);
    } catch (e) {
      report(e);
    } finally {
      busy = false;
    }
  }
  async function discard() {
    if (busy || !window.confirm(t("confirmDiscard"))) return;
    busy = true;
    try {
      if (active) await active;
      await api("mail/drafts/" + draft.id, "DELETE", { revision });
      close(null);
    } catch (e) {
      report(e);
    } finally {
      busy = false;
    }
  }
  async function keepCopy(textOnly = false) {
    if (busy) return;
    busy = true;
    try {
      if (textOnly) await api("mail/drafts", "POST", content);
      else await api("mail/drafts/" + draft.id + "/copy", "POST", {
        content, attachments: attachments.map(file => file.id),
      });
      close(false);
    } catch (e) {
      if (!textOnly && e instanceof ApiError && e.code === "draft_conflict") error = "draftCopyFilesChanged";
      else report(e);
    } finally {
      busy = false;
    }
  }
  function saveNow() {
    error = "";
    void flush().catch(report);
  }
  function shortcut(e: KeyboardEvent) {
    if (
      e.defaultPrevented ||
      e.isComposing ||
      e.keyCode === 229 ||
      e.ctrlKey === e.metaKey ||
      e.altKey ||
      e.shiftKey ||
      e.key.toLowerCase() !== "s"
    )
      return;
    e.preventDefault();
    if (busy || e.repeat) return;
    saveNow();
  }
  function unload(e: BeforeUnloadEvent) {
    if (dirty || saving) {
      e.preventDefault();
      e.returnValue = "";
    }
  }
</script>

<svelte:window onbeforeunload={unload} onkeydown={shortcut} />
<section class="compose">
  <PageTitle title={t("compose")}/>
  <div class="address">
    <SenderPicker bind:value={content.from} disabled={busy} {t}/>
    <Field
      label={t("toMail")}
      bind:value={content.to}
      disabled={busy}
      required={false}
    />
    <Field
      label={t("ccMail")}
      bind:value={content.cc}
      disabled={busy}
      required={false}
    />
    <Field
      label={t("bccMail")}
      bind:value={content.bcc}
      disabled={busy}
      required={false}
    />
    <Field
      label={t("subjectMail")}
      bind:value={content.subject}
      disabled={busy}
      required={false}
    />
  </div>
  <div class="actions">
    <Dropdown
      label={t("bodyFormat")}
      selected={content.plain_text ? "plain" : "markdown"}
      options={[
        { value: "markdown", name: t("markdownFormat") },
        { value: "plain", name: t("plainFormat") },
      ]}
      change={(value) => (content.plain_text = value === "plain")}
      disabled={busy}
    />
    {#if !content.plain_text}
      <Dropdown
        label={t("composeView")}
        selected={view}
        options={[
          { value: "split", name: t("splitView") },
          { value: "editor", name: t("editorOnly") },
          { value: "preview", name: t("previewOnly") },
        ]}
        change={(value) => (view = value)}
        disabled={busy}
      />
    {/if}
  </div>
  <div class:split={showPreview && showEditor}>
    {#if showEditor}<TextArea
        label={t(content.plain_text ? "plainBody" : "markdownBody")}
        bind:value={content.markdown}
        disabled={busy}
      />
    {/if}
    {#if showPreview}<section>
        <h2>{t("livePreview")}</h2>
        {#if previewError}<p role="alert">{t("previewError")}</p>{:else}<MailBodyFrame title={t("livePreview")} html={preview} composer />{/if}
      </section>{/if}
  </div>
  <section aria-label={t("attachments")} ondragover={(event) => event.preventDefault()}
    ondrop={(event) => {event.preventDefault(); void changeFiles(Array.from(event.dataTransfer?.files ?? []));}}>
    <input hidden multiple type="file" bind:this={picker} onchange={() => changeFiles(Array.from(picker.files ?? []))} />
    <Button variant="secondary" disabled={busy} onclick={() => picker.click()}>{t("attachFiles")}</Button>
    <p>{t("attachmentLimits")}</p>
    {#each attachments as file (file.id)}
      <div class="actions"><span>{file.name}</span>
        <Button variant="plain" disabled={busy} onclick={() => changeFiles([],file.id)}>{t("removeAttachment")}</Button>
      </div>
    {/each}
  </section>
  <p role="status">{t(saving || dirty ? "draftPending" : "draftSaved")}</p>
  {#if error || attachmentError}<p role="alert">{t(error || attachmentError)}</p>{/if}
  <div class="actions">
    <Button
      disabled={busy ||
        !(content.to.trim() || content.cc.trim() || content.bcc.trim())}
      onclick={() => finish(true)}>{t("sendMail")}</Button
    >
    <Button variant="secondary" disabled={busy} onclick={() => finish(false)}
      >{t("saveClose")}</Button
    >
    <Button variant="plain" disabled={busy} onclick={discard}
      >{t("discardDraft")}</Button
    >
    {#if !busy && !dirty && !saving && !error}
      <a href={"/api/mail/drafts/" + draft.id + "/original?revision=" + revision} download="draft.eml">{t("downloadDraft")}</a>
    {/if}
    {#if error}
      {#if error === "storage_full" && dirty && failedSnapshot !== undefined}
        <Button variant="secondary" disabled={busy || saving} onclick={saveNow}>{t("retryDraftSave")}</Button>
      {/if}
      <Button variant="secondary" disabled={busy} onclick={() => keepCopy()}>{t("saveCopy")}</Button>
      {#if attachments.length || error === "not_found"}
        <Button variant="plain" disabled={busy} onclick={() => keepCopy(true)}>{t("saveTextCopy")}</Button>
      {/if}
      <Button
        variant="plain"
        disabled={busy}
        onclick={() => {
          if (!dirty || window.confirm(t("dropEdits"))) close(false);
        }}>{t("back")}</Button
      >{/if}
  </div>
</section>

<style>
  .compose {
    padding: var(--space-xl);
    display: grid;
    gap: var(--space-lg);
  }
  .address,
  .split {
    display: grid;
    gap: var(--space-md);
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: var(--text-callout-size);
  }
  @media (max-width: 599px) {
    .address,
    .split {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
