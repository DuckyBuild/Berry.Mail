<script lang="ts">
  import { onMount, type Snippet } from "svelte";
  import HeadingLabel from "./HeadingLabel.svelte";
  import { type IconName } from "../DesignIcon.svelte";
  import NavList from "../DesignNavList.svelte";
  import StampMark from "./StampMark.svelte";
  import TabBar from "./TabBar.svelte";
  import BottomSheet from "./BottomSheet.svelte";
  type Item = { id: string; text: string; icon?: IconName };
  let {
    brand,
    pageTitle,
    items,
    current,
    label,
    actions,
    actionsLabel,
    moreLabel,
    closeLabel,
    sheetOnly = [],
    settings,
    status,
    disabled = false,
    select,
  }: {
    brand: string;
    pageTitle: string;
    items: Item[];
    current: string | null;
    label: string;
    actions: Item[];
    actionsLabel: string;
    /** 탭 막대의 '더 보기' 이름과 펼친 판의 닫기 이름. */
    moreLabel: string;
    closeLabel: string;
    /** 탭으로 올리지 않고 '더 보기' 목록에 두는 항목. */
    sheetOnly?: string[];
    /** '더 보기' 판 아래 줄에 넣는 설정(테마·언어 등). */
    settings?: Snippet;
    /** 위 막대 아래 가장자리에 겹쳐 그리는 상태 표시(불러오는 중 막대 등). */
    status?: Snippet;
    disabled?: boolean;
    select: (id: string) => void;
  } = $props();
  /** 좁은 화면 탭 막대에 올리는 최대 항목 수. 나머지와 '더 보기'를 더해 5칸을 넘지 않는다. 넓은 화면은 모두 올린다. */
  const COMPACT_TAB_LIMIT = 4;
  let compact = $state(false),
    sheet = $state(false);
  onMount(() => {
    const width = getComputedStyle(document.documentElement).getPropertyValue("--breakpoint-regular").trim();
    const query = matchMedia(`(max-width: ${width || "600px"})`);
    const update = () => {
      compact = query.matches;
      sheet = false;
    };
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  });
  const entries = $derived([...items, ...actions]);
  const tabs = $derived(
    entries.filter((item) => !sheetOnly.includes(item.id)).slice(0, compact ? COMPACT_TAB_LIMIT : undefined),
  );
  const sheetList = $derived(entries.filter(item => !tabs.includes(item)));
  const tabItems = $derived([
    ...tabs.map((item) => ({ ...item, icon: item.icon ?? ("overview" as IconName) })),
    { id: "more", text: moreLabel, icon: "more" as IconName, expanded: sheet },
  ]);
  // '더 보기' 안 항목이 열려 있으면 '더 보기' 탭을 현재 위치로 보인다.
  const tabCurrent = $derived(current !== null && !tabs.some((item) => item.id === current) && entries.some((item) => item.id === current) ? "more" : current);
  function choose(id: string) {
    sheet = false;
    select(id);
  }
</script>

<!-- 감싸는 상자 없이 위 막대는 패널 앞(맨 위)에, 탭 막대는 화면 아래에 떠서 놓인다. -->
<div class="NavBars">
  <!-- 페이지 맨 위에 고정되는 제품 이름 막대. 본문만 그 아래에서 스크롤한다. -->
  <header class="top">
    <StampMark />
    <span class="name">{brand}</span>
    {#if pageTitle}<h1 title={pageTitle}><HeadingLabel text={pageTitle} icon={entries.find(item => item.id === current)?.icon ?? "overview"}/></h1>{/if}
    {#if status}{@render status()}{/if}
  </header>
  <TabBar
    items={tabItems}
    current={tabCurrent}
    {label}
    {disabled}
    select={(id) => {
      if (id === "more") sheet = !sheet;
      else choose(id);
    }}
  />
  <BottomSheet bar bind:open={sheet} label={moreLabel} {closeLabel}>
    {#if sheetList.length}<NavList items={sheetList} {current} label={actionsLabel} {disabled} kind="button" select={choose} />{/if}
    {#if settings}<div class="settings">{@render settings()}</div>{/if}
  </BottomSheet>
</div>

<style>
  .NavBars {
    display: contents;
  }
  .top {
    position: relative;
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-sm);
    min-width: 0;
    min-height: calc(var(--space-xxxl) + var(--space-sm) + env(safe-area-inset-top, 0px));
    padding: env(safe-area-inset-top, 0px) var(--space-xl) 0;
    background: transparent;
    color: var(--color-text);
    font-size: var(--text-headline-size);
    line-height: var(--text-headline-line);
    font-weight: var(--text-headline-weight);
    white-space: nowrap;
  }
  .name {
    min-width: 0;
    font-family: var(--font-family-mono);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .top h1 {
    margin: 0 0 0 auto;
    min-width: 0;
    font: inherit;
    text-align: end;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .settings {
    display:flex;
    align-items:center;
    flex-wrap:wrap;
    gap:var(--space-sm);
    padding-top:var(--space-sm);
    border-top:var(--size-border) solid var(--color-divider);
  }
  @media (max-width: 600px) {
    .top {
      min-height: calc(var(--space-xxxl) + var(--space-xs) + env(safe-area-inset-top, 0px));
      padding-inline: var(--space-lg);
    }
  }
</style>
