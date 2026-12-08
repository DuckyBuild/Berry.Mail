<script lang="ts">
  type Item = { id: string; text: string };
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
    select: (id: string) => void;
  } = $props();
</script>

<!-- 알약 모양 칩을 한 줄로 늘어놓은 이동 메뉴. 넘치면 가로로 민다. -->
<nav class="ChipNav" aria-label={label}>
  <ul>
    {#each items as item (item.id)}
      <li>
        <a
          href={"#" + item.id}
          aria-current={item.id === current ? "page" : undefined}
          aria-disabled={disabled || undefined}
          onclick={(e) => {
            e.preventDefault();
            if (!disabled && item.id !== current) select(item.id);
          }}>{item.text}</a
        >
      </li>
    {/each}
  </ul>
</nav>

<style>
  .ChipNav {
    min-width: 0;
  }
  ul {
    display: flex;
    gap: var(--space-sm);
    margin: 0;
    padding: 0;
    list-style: none;
    overflow-x: auto;
    scrollbar-width: none;
  }
  li {
    flex: none;
    padding: 0;
  }
  a {
    display: flex;
    align-items: center;
    min-height: var(--size-hit-touch);
    padding: 0 var(--space-lg);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-full);
    background: var(--glass-fill);
    box-shadow: var(--glass-shadow-flat);
    color: var(--color-text);
    text-decoration: none;
    white-space: nowrap;
    transition: background-color var(--motion-fast) var(--easing-standard);
  }
  a:hover:not([aria-disabled]):not([aria-current]) {
    color: var(--color-berry-ink);
  }
  a[aria-current="page"] {
    background: var(--tint-berry);
    color: var(--color-berry-ink);
    font-weight: var(--text-body-bold-weight);
  }
  a[aria-disabled] {
    cursor: wait;
  }
  a:focus-visible {
    outline-offset: calc(var(--size-focus-ring) * -1);
  }
  @media (prefers-reduced-motion: reduce) {
    a {
      transition: none;
    }
  }
</style>
