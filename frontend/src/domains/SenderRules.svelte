<script module lang="ts">
  import { api, type Page } from "../services/api";
  type Rule = { sender: string; spam: boolean };
  export type RulePage = Page<Rule, string>;
  type Scope = number | null | "server";
  function base(scope: Scope) {
    if (scope === "server") return "system";
    return scope === null ? "mail" : "domains/" + scope;
  }
  function path(scope: Scope) {
    return base(scope) + "/sender-rules";
  }
  export function thresholdPath(scope: Scope) {
    return base(scope) + "/content-threshold";
  }
  export function readRules(domain: number | null | "server", after: string | null = null) {
    return api<RulePage>(
      path(domain) +
        (after === null ? "" : "?after=" + encodeURIComponent(after)),
    );
  }
</script>

<script lang="ts">
  import { untrack } from "svelte";
  import Button from "../design/DesignButton.svelte";
  import Dropdown from "../design/DesignDropdownButton.svelte";
  import Field from "../design/DesignTextField.svelte";
  import Card from "../design/DesignCard.svelte";
  import PageHeader from "../design/Widgets/PageHeader.svelte";
  import type { Domain } from "../services/domain-directory";
  let {
    domain,
    server,
    initial,
    threshold,
    t,
    act,
    busy,
    back,
  }: {
    domain: Domain | null;
    server: boolean;
    initial: RulePage;
    threshold: number | null;
    t: (key: string) => string;
    act: (fn: () => Promise<void>) => Promise<void>;
    busy: boolean;
    back?: () => void;
  } = $props();
  // 본문 검사 항목과 점수. 합계가 기준 점수 이상이면 스팸함으로 보낸다.
  const scoreRules = [
    { name: "spamRuleLink", points: "spamPointsOne" },
    { name: "spamRuleExecutable", points: "spamPointsTwo" },
  ];
  let rules = $state(untrack(() => initial)),
    sender = $state(""),
    folder = $state("Spam"),
    adding = $state(false),
    notice = $state("");
  const scope = $derived(server ? "server" : domain?.id ?? null);
  let savedThreshold = $state(untrack(() => threshold));
  let selectedThreshold = $state(untrack(() => threshold === null ? "inherit" : String(threshold)));
  const selectedValue = $derived(selectedThreshold === "inherit" ? null : Number(selectedThreshold));
  async function saveThreshold() {
    notice = "";
    const value = selectedValue;
    await api(thresholdPath(scope), "PUT", value);
    savedThreshold = value;
    notice = "thresholdSaved";
  }
  async function more() {
    const page = await readRules(scope, rules.next);
    rules = { items: [...rules.items, ...page.items], next: page.next };
  }
  async function save() {
    notice = "";
    await api(path(scope), "PUT", {
      sender: sender.trim(),
      spam: folder === "Spam",
    });
    sender = "";
    adding = false;
    rules = await readRules(scope);
    notice = "ruleSaved";
  }
  async function remove(value: string) {
    if (!window.confirm(t("ruleConfirm").replace("{sender}", () => value)))
      return;
    notice = "";
    await api(path(scope), "DELETE", { sender: value });
    rules = { ...rules, items: rules.items.filter((r) => r.sender !== value) };
    notice = "ruleRemoved";
  }
</script>

<div class="page">
  <PageHeader title={t(server ? "spamRulesTitle" : domain ? "senderRules" : "personalSenderRules")}
    description={domain ? domain.name : t(server ? "spamServerDescription" : "spamPersonalDescription")}>
    {#snippet actions()}
      {#if back}<Button variant="plain" disabled={busy} onclick={back}>{t("back")}</Button>{/if}
    {/snippet}
  </PageHeader>
  {#if notice}<div role="status">{t(notice)}</div>{/if}
  <div class="cards">
    <Card borderless={!!domain} icon="security" title={t("spamContentCheck")}>
      <!-- 긴 설명 대신 '검사 항목 – 점수' 줄로 보인다. -->
      <dl class="scores">
        {#each scoreRules as rule (rule.name)}
          <div class="score"><dt>{t(rule.name)}</dt><dd>{t(rule.points)}</dd></div>
        {/each}
      </dl>
      <div class="threshold">
        <div class="pick">
          <span class="caption">{t("spamThresholdHint")}</span>
          <Dropdown size="large" selected={selectedThreshold} label={t("spamThreshold")}
            options={[...(server ? [] : [{value:"inherit", name:t(scope === null ? "inheritDomainThreshold" : "inheritContentThreshold")}]), ...["1","2","3"].map(value => ({value, name:t("spamPointsValue").replace("{n}", value)}))]}
            change={value => selectedThreshold = value} disabled={busy} />
        </div>
        <Button variant="secondary" size="large" disabled={busy || selectedValue === savedThreshold}
          onclick={()=>act(saveThreshold)}>{t("saveShort")}</Button>
      </div>
    </Card>
    <Card borderless={!!domain} transparent={!!domain} icon="rules" title={t("senderRules")} subtitle={t("ruleSubtitle")} flush>
      {#snippet actions()}
        <Button variant={adding ? "plain" : "primary"} disabled={busy} expanded={adding}
          onclick={() => { adding = !adding; sender = ""; }}>{t(adding ? "cancelEdit" : "ruleAdd")}</Button>
      {/snippet}
      {#if adding}
        <form
          class="add"
          onsubmit={(e) => {
            e.preventDefault();
            if (!busy && sender.trim()) void act(save);
          }}
        >
          <Field label={t("ruleSender")} bind:value={sender} disabled={busy} />
          <div class="pick">
            <span class="caption">{t("ruleFolder")}</span>
            <Dropdown
              selected={folder}
              options={["Spam", "Inbox"].map((value) => ({
                value,
                name: t("folder" + value),
              }))}
              label={t("ruleFolder")}
              change={(v) => (folder = v)}
              disabled={busy}
            />
          </div>
          <Button type="submit" disabled={busy || !sender.trim()}>{t("ruleSave")}</Button>
        </form>
      {/if}
      {#if !rules.items.length && rules.next === null}
        <div class="empty">
          <p>{t("ruleEmpty")}</p>
          <p>{t("ruleEmptyHint")}</p>
        </div>
      {:else}
        {#each rules.items as rule (rule.sender)}
          <div class="row item">
            <div class="text">
              <strong class="address">{rule.sender}</strong>
              <span class="sub">{t(rule.spam ? "folderSpam" : "folderInbox")}</span>
            </div>
            <Button variant="secondary" size="small" disabled={busy}
              onclick={() => act(() => remove(rule.sender))}>{t("ruleRemove")}</Button>
          </div>
        {/each}
        {#if rules.next !== null}<div class="more"><Button variant="secondary" size="small" disabled={busy}
            onclick={() => act(more)}>{t("loadMore")}</Button></div>{/if}
      {/if}
      {#snippet footer()}<span>{t("ruleOrder")}</span>{/snippet}
    </Card>
  </div>
</div>

<style>
  .cards {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-items: start;
    gap: var(--space-lg);
  }
  .caption {
    font-weight: var(--text-body-bold-weight);
  }
  .scores {
    display: grid;
    gap: var(--space-xs);
    margin: 0;
  }
  .score {
    display: flex;
    justify-content: space-between;
    gap: var(--space-lg);
  }
  .score dt {
    color: var(--color-text-secondary);
    word-break: keep-all;
  }
  .score dd {
    flex: none;
    margin: 0;
    font-family: var(--font-family-mono);
  }
  /* 기준 점수 선택과 저장 단추를 한 줄에 둔다. */
  .threshold,
  .add {
    display: flex;
    align-items: flex-end;
    gap: var(--space-sm);
  }
  .pick {
    display: grid;
    flex: 1;
    gap: var(--space-sm);
    min-width: 0;
  }
  .pick > :global(.DesignDropdownButton) {
    display: grid;
  }
  .add {
    flex-wrap: wrap;
    padding: var(--space-lg) var(--space-xl);
    border-bottom: var(--size-border) solid var(--color-divider);
  }
  .add > :global(:first-child) {
    flex: 1 1 calc(var(--space-xxxl) * 5);
  }
  .add .pick {
    flex: 0 1 calc(var(--space-xxxl) * 4);
  }
  .empty {
    display: grid;
    gap: 0;
    padding: var(--space-xl);
    color: var(--color-text-secondary);
    text-align: center;
    word-break: keep-all;
  }
  .empty p {
    margin: 0;
  }
  .item {
    flex-wrap: nowrap;
    padding: var(--space-md) var(--space-xl);
  }
  .item + .item {
    border-top: var(--size-border) solid var(--color-divider);
  }
  .text {
    display: grid;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .sub {
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  .address {
    font-family: var(--font-family-mono);
  }
  .more {
    padding: var(--space-md) var(--space-xl);
    border-top: var(--size-border) solid var(--color-divider);
  }
  @media (max-width: 600px) {
    .add,
    .item,
    .more {
      padding-inline: var(--space-lg);
    }
  }
</style>
