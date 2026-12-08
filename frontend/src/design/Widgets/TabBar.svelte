<script lang="ts">
  import Icon, { type IconName } from "../DesignIcon.svelte";
  /** expanded가 있으면 화면 이동이 아니라 시트·메뉴를 여는 단추로 그린다. 메뉴 단추에는 지정된 아이콘을 표시한다. */
  type Item = { id: string; text: string; icon?: IconName; expanded?: boolean };
  let {
    items,
    current,
    label,
    disabled = false,
    select,
  }: {
    items: Item[];
    current: string | null;
    label: string;
    disabled?: boolean;
    select: (id: string, target: HTMLElement) => void;
  } = $props();
  // 탭 막대 위에 떠야 하는 요소(쓰기 단추 등)와 같은 자리에 펼치는 판이 쓰도록
  // 높이(아래 여백 포함)를 --tab-bar-height로, 막대 너비를 --tab-bar-width로 알린다.
  let height = $state(0),
    width = $state(0);
  let bar: HTMLUListElement;
  let indicator = $state<{left:number;width:number}|null>(null);
  const highlighted = $derived(items.find(item => item.expanded)?.id ?? current);
  $effect(() => {
    // Measure the actual tab: the More button is narrower than the links.
    width;
    const tab = bar?.children[items.findIndex(item => item.id === highlighted)] as HTMLElement | undefined;
    indicator = tab ? {left:tab.offsetLeft,width:tab.offsetWidth} : null;
  });
  $effect(() => {
    const root = document.documentElement.style;
    root.setProperty("--tab-bar-height", `${height}px`);
    root.setProperty("--tab-bar-width", `${width}px`);
    return () => {
      root.removeProperty("--tab-bar-height");
      root.removeProperty("--tab-bar-width");
    };
  });
</script>

<!-- 화면 아래쪽에 떠 있는 탭 막대. 칸마다 이름 한 줄이다. -->
<nav class="TabBar" aria-label={label} bind:clientHeight={height}>
  <ul bind:this={bar} bind:offsetWidth={width} class:marked={!!indicator}
    style:--indicator-x={(indicator?.left ?? 0) + "px"} style:--indicator-width={(indicator?.width ?? 0) + "px"}>
    {#each items as item (item.id)}
      <li class:icon-only={item.expanded !== undefined}>
        {#if item.expanded === undefined}
          <a
            class="item"
            title={item.text}
            aria-label={item.text}
            href={"#" + item.id}
            aria-current={item.id === current ? "page" : undefined}
            aria-disabled={disabled || undefined}
            onclick={(e) => {
              e.preventDefault();
              if (!disabled) select(item.id, e.currentTarget);
            }}
          >
            {#if item.icon}<Icon name={item.icon}/>{/if}
            <span class="text">{item.text}</span>
          </a>
        {:else}
          <!-- 판 안 항목의 화면이 열려 있으면 이 단추를 현재 위치로 칠한다. -->
          <button
            class="item"
            class:here={item.id === current}
            aria-current={item.id === current ? "page" : undefined}
            type="button"
            aria-label={item.text}
            title={item.text}
            aria-haspopup="dialog"
            aria-expanded={item.expanded}
            onclick={(e) => select(item.id, e.currentTarget)}
          >
            {#if item.icon}<Icon name={item.icon}/>{:else}<span class="text">{item.text}</span>{/if}
          </button>
        {/if}
      </li>
    {/each}
  </ul>
</nav>

<style>
  /* 화면 아래 가장자리에서 조금 떠 있는 둥근 막대다. 바깥 nav는 투명한 자리(여백 포함)이고 막대 모양은 ul이 그린다.
     nav 높이(여백 포함)를 --tab-bar-height로 알리므로 본문과 떠 있는 단추가 그만큼 비켜 선다. */
  .TabBar {
    position: fixed;
    z-index: 3;
    inset-inline: 0;
    bottom: 0;
    padding: 0 var(--tab-bar-inset) calc(var(--tab-bar-inset) + env(safe-area-inset-bottom, 0px));
    pointer-events: none;
  }
  ul {
    position: relative;
    isolation: isolate;
    display: flex;
    gap: var(--space-xs);
    width: var(--breakpoint-regular);
    max-width: 100%;
    margin: 0 auto;
    padding: var(--space-sm);
    list-style: none;
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xxl);
    box-shadow: var(--glass-shadow), var(--shadow-mid);
    pointer-events: auto;
  }
  ul.marked::before {
    content: "";
    position: absolute;
    z-index: -1;
    pointer-events: none;
    left: 0;
    inset-block: var(--space-sm);
    width: var(--indicator-width);
    transform: translateX(var(--indicator-x));
    border-radius: var(--radius-xl);
    background: var(--tint-berry);
    box-shadow: var(--glass-shadow-flat);
    transition: transform var(--motion-normal) var(--easing-standard), width var(--motion-normal) var(--easing-standard);
  }
  li {
    flex: 1 1 0;
    min-width: 0;
    padding: 0;
  }
  .item {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: var(--space-xs);
    width: 100%;
    min-height: var(--tab-control-height);
    padding: 0 var(--space-sm);
    border: var(--size-rim) solid transparent;
    /* 막대 모서리(xxl)에서 막대 안쪽 여백(sm)을 뺀 반지름이다. */
    border-radius: var(--radius-xl);
    background: transparent;
    color: var(--color-text-secondary);
    font: inherit;
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    text-decoration: none;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--easing-standard);
  }
  @media (max-width: 600px) {
    a.item .text { display: none; }
    .item {
      padding-inline: var(--space-xs);
    }
  }
  @media (max-width: 600px) and (pointer: coarse) {
    .item {
      position: relative;
    }
    .item::after {
      content: "";
      position: absolute;
      inset-inline: 0;
      top: 50%;
      height: var(--size-hit-touch);
      transform: translateY(-50%);
    }
  }
  li.icon-only { flex: none; width: var(--size-hit-touch); }
  .text {
    min-width: 0;    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  @media (hover: hover) {
    .item:hover:not([aria-disabled]):not([aria-current="page"]):not(.here):not([aria-expanded="true"]) {
      background: var(--color-soft);
    }
  }
  .item[aria-current="page"],
  .item.here,
  .item[aria-expanded="true"] {
    color: var(--color-berry-ink);
    font-weight: var(--text-body-bold-weight);
  }
  .item[aria-disabled] {
    cursor: wait;
  }
  .item:focus-visible {
    outline-offset: calc(var(--size-focus-ring) * -1);
  }
  @media (prefers-reduced-motion: reduce) {
    ul.marked::before, .item {
      transition: none;
    }
  }
</style>
