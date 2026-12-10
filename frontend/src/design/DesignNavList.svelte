<script lang="ts">
  import Icon, { type IconName } from "./DesignIcon.svelte";
  type Item = { id: string; text: string; icon?: IconName };
  let {
    items,
    current,
    label,
    disabled = false,
    collapsed = false,
    compactRow = false,
    kind = "link",
    select,
  }: {
    items: Item[];
    current: string | null;
    label: string;
    disabled?: boolean;
    collapsed?: boolean;
    /** 좁은 화면(compact)에서 세로 목록 대신 가로로 미는 알약 한 줄로 늘어놓는다. */
    compactRow?: boolean;
    /** link: 화면 이동 링크(nav), button: 동작 단추 묶음(group). 모양은 같다. */
    kind?: "link" | "button";
    select: (id: string) => void;
  } = $props();
</script>

{#snippet content(item: Item)}
  {#if item.icon}<Icon name={item.icon} />{/if}
  <span class="text">{item.text}</span>
{/snippet}

<svelte:element
  this={kind === "link" ? "nav" : "div"}
  class="DesignNavList"
  class:collapsed
  class:compactRow
  role={kind === "link" ? undefined : "group"}
  aria-label={label}
>
  <ul>
    {#each items as item (item.id)}
      <li>
        {#if kind === "link"}
          <a
            class="item"
            href={"#" + item.id}
            data-label={item.text}
            aria-label={item.text}
            aria-current={item.id === current ? "page" : undefined}
            aria-disabled={disabled || undefined}
            onclick={(e) => {
              e.preventDefault();
              if (!disabled) select(item.id);
            }}>{@render content(item)}</a>
        {:else}
          <button
            class="item"
            type="button"
            data-label={item.text}
            aria-label={item.text}
            aria-current={item.id === current ? "page" : undefined}
            aria-disabled={disabled || undefined}
            onclick={() => {
              if (!disabled) select(item.id);
            }}>{@render content(item)}</button>
        {/if}
      </li>
    {/each}
  </ul>
</svelte:element>

<style>
  ul {
    display: grid;
    gap: var(--space-xs);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: 0;
  }
  .item {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--space-md);
    width: 100%;
    min-height: var(--size-hit-touch);
    /* 아이콘을 hitTouch 칸 가운데에 두어 접어도 펼쳐도 같은 자리에 있게 한다. */
    padding: 0 var(--space-md) 0 calc((var(--size-hit-touch) - var(--size-icon)) / 2);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-lg);
    background: transparent;
    color: var(--color-text-secondary);
    font: inherit;
    text-align: start;
    cursor: pointer;
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
    text-decoration: none;
    transition: background-color var(--motion-fast) var(--easing-standard), color var(--motion-fast) var(--easing-standard);
  }
  .item:hover:not([aria-disabled], [aria-current]) {
    background: var(--color-glass-row);
    color: var(--color-text);
  }
  .item[aria-current="page"] {
    background: var(--tint-berry);
    box-shadow: var(--glass-shadow-flat);
    color: var(--color-berry-ink);
    font-weight: var(--text-body-bold-weight);
  }
  .item[aria-disabled] {
    cursor: wait;
  }
  .text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .collapsed .item {
    width: var(--size-hit-touch);
  }
  /* 접힌 상태에서 올리면 오른쪽에 이름 말풍선을 띄운다. */
  .collapsed .item::after {
    content: attr(data-label);
    position: absolute;
    z-index: 4;
    top: 50%;
    inset-inline-start: calc(100% + var(--space-sm));
    padding: var(--space-xs) var(--space-sm);
    border-radius: var(--radius-md);
    background: var(--color-text);
    color: var(--color-panel);
    box-shadow: var(--shadow-mid);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    font-weight: var(--text-body-weight);
    white-space: nowrap;
    opacity: 0;
    pointer-events: none;
    transform: translateY(-50%);
    transition: opacity var(--motion-fast) var(--easing-standard);
  }
  .collapsed .item:hover::after,
  .collapsed .item:focus-visible::after {
    opacity: 1;
  }
  .collapsed .text {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  @media (max-width: 599px) {
    .compactRow ul {
      display: flex;
      gap: var(--space-sm);
      overflow-x: auto;
      scrollbar-width: none;
    }
    .compactRow li {
      flex: none;
    }
    .compactRow .item {
      width: auto;
      gap: var(--space-sm);
      padding: 0 var(--space-lg) 0 var(--space-md);
      border-radius: var(--radius-full);
      background: var(--glass-fill);
      box-shadow: var(--glass-shadow-flat);
      color: var(--color-text);
    }
    .compactRow .item[aria-current="page"] {
      background: var(--tint-berry);
      color: var(--color-berry-ink);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .item,
    .item::after {
      transition: none;
    }
  }
</style>
