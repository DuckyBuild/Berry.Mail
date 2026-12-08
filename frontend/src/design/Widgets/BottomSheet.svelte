<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "../DesignIcon.svelte";
  let {
    open = $bindable(false),
    label,
    closeLabel,
    bar = false,
    header,
    children,
  }: {
    open?: boolean;
    label: string;
    closeLabel: string;
    bar?: boolean;
    header?: Snippet;
    children: Snippet;
  } = $props();
  let closer = $state<HTMLButtonElement>(), sheet = $state<HTMLDivElement>();
  // 열리면 닫기 단추로 포커스를 옮기고, 닫히면(닫기 단추가 사라지면) 연 요소로 돌려준다.
  $effect(() => {
    if (!open || !closer) return;
    const opener = document.activeElement as HTMLElement | null;
    closer.focus();
    return () => opener?.focus();
  });
</script>

<svelte:window
  onkeydown={(e) => {
    // 시트 안 펼침 목록이 먼저 Esc를 처리했으면(defaultPrevented) 시트는 그대로 둔다.
    if (!open || e.defaultPrevented) return;
    if (e.key === "Escape") open = false;
    // Tab은 시트 안에서만 돈다.
    if (e.key === "Tab" && sheet) {
      const all = [...sheet.querySelectorAll<HTMLElement>("button, a[href], input, select, textarea, [tabindex]:not([tabindex='-1'])")]
        .filter((el) => !el.hasAttribute("disabled"));
      const first = all[0], last = all[all.length - 1];
      if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last?.focus(); }
      else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first?.focus(); }
    }
  }}
/>
{#if open}
  <div class="BottomSheet">
    <button type="button" class="backdrop" tabindex="-1" aria-hidden="true" onclick={() => (open = false)}></button>
    <!-- 제목(header)이 없으면 닫기 단추는 첫 내용 줄의 오른쪽 끝에 놓인다. -->
    <div class="sheet" class:bar bind:this={sheet} role="dialog" aria-modal="true" aria-label={label}>
      {#if header}<div class="title">{@render header()}</div>{/if}
      {@render children()}
      <button type="button" class="close" aria-label={closeLabel} bind:this={closer} onclick={() => (open = false)}>
        <Icon name="close" large />
      </button>
    </div>
  </div>
{/if}

<style>
  /* 화면 아래에서 떠 있는 둥근 판이다. 탭 막대와 같은 너비(--tab-bar-width)·여백·모서리·그림자를 쓰고,
     탭 막대를 덮으며 그 자리에 펼쳐진다.
     스크롤은 판이 아니라 덮개 전체가 한다. 판 안에서 여는 펼침 목록이 판 가장자리에 잘리지 않는다. */
  .BottomSheet {
    position: fixed;
    z-index: 10;
    inset: 0;
    display: grid;
    align-items: end;
    justify-items: center;
    padding: 0 var(--tab-bar-inset) calc(var(--tab-bar-inset) + env(safe-area-inset-bottom, 0px));
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .backdrop {
    position: fixed;
    inset: 0;
    padding: 0;
    border: 0;
    background: var(--color-overlay);
    cursor: default;
  }
  /* 두 칸 격자: 첫 줄은 [제목 또는 첫 내용][닫기], 그 아래 내용은 두 칸을 다 쓴다. */
  .sheet {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: start;
    gap: var(--space-sm) var(--space-xs);
    width: min(100%, var(--tab-bar-width, 100%));
    margin-top: var(--space-xxxl);
    padding: var(--space-sm);
    background: var(--glass-fill);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xxl);
    box-shadow: var(--glass-shadow), var(--shadow-mid);
    transform-origin: bottom right;
    animation: rise var(--motion-fast) var(--easing-standard);
  }
  .sheet > :global(*) {
    grid-column: 1 / -1;
    min-width: 0;
  }
  .sheet > :global(:first-child) {
    grid-row: 1;
    grid-column: 1;
  }
  .title {
    align-self: center;
    display: flex;
    align-items: center;
    gap: var(--space-sm);
    min-width: 0;
    overflow: hidden;
    font-size: var(--text-callout-size);
    line-height: var(--text-callout-line);
    font-weight: var(--text-body-bold-weight);
    white-space: nowrap;
  }
  .sheet > .close {
    grid-row: 1;
    grid-column: 2;
    display: grid;
    flex: none;
    place-items: center;
    width: var(--size-hit-touch);
    height: var(--size-hit-touch);
    padding: 0;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--color-text);
    cursor: pointer;
  }
  .BottomSheet:has(.bar) {
    grid-template-columns:minmax(0,1fr);
    padding-bottom:calc(var(--tab-bar-height) + var(--space-sm));
  }
  .sheet.bar { transform-origin:bottom center; }
  @media (prefers-reduced-motion:no-preference) {
    .sheet.bar { animation:menu-rise var(--motion-normal) var(--easing-standard); }
  }
  @keyframes menu-rise {
    from { transform:translateY(var(--space-xl)); opacity:0; }
  }
  .close:hover {
    background: var(--color-soft);
  }
  @keyframes rise {
    from {
      transform: translateY(var(--space-sm));
      opacity: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .sheet {
      animation: none;
    }
  }
</style>
