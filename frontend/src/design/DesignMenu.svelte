<script lang="ts">
  import { onMount } from "svelte";
  import type {Snippet} from "svelte";
  import Icon from "./DesignIcon.svelte";
  let {
    options,
    optionIcon,
    selected,
    choose,
    close,
    label,
    size = "medium",
  }: {
    optionIcon?: Snippet<[{value:string;name:string}]>;
    options: { value: string; name: string }[];
    selected: string;
    choose: (s: string) => void;
    close: () => void;
    label: string;
    size?: "small" | "medium" | "large";
  } = $props();
  let menu: HTMLDivElement;
  let above = $state(false),
    start = $state(false);
  onMount(() => {
    // 자리 잡기(auto): 아래 공간이 모자라면 위로, 창 앞쪽 끝을 넘으면 버튼 앞쪽 끝에 맞춰 연다.
    const box = menu.getBoundingClientRect(),
      button = menu.parentElement?.getBoundingClientRect();
    if (button && box.bottom > innerHeight && button.top - box.height > innerHeight - box.bottom) above = true;
    if (box.left < 0) start = true;
    (menu.querySelector<HTMLButtonElement>('[aria-checked="true"]') ?? menu.querySelector("button"))?.focus();
  });
  function keys(e: KeyboardEvent) {
    const buttons = Array.from(menu.querySelectorAll("button")),
      i = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    // 끝에서 멈춘다(돌아가지 않는다).
    const n =
      e.key === "Home"
        ? 0
        : e.key === "End"
          ? buttons.length - 1
          : e.key === "ArrowDown"
            ? Math.min(i + 1, buttons.length - 1)
            : e.key === "ArrowUp"
              ? Math.max(i - 1, 0)
              : -1;
    if (n >= 0) {
      e.preventDefault();
      buttons[n].focus();
    }
  }
</script>

<div
  class="DesignMenu {size}"
  class:above
  class:start
  role="menu"
  tabindex="-1"
  aria-label={label}
  bind:this={menu}
  onkeydown={keys}
>
  {#each options as option (option.value)}<button
      type="button"
      role="menuitemradio"
      aria-checked={option.value === selected}
      onclick={() => choose(option.value)}
    >
      {@render optionIcon?.(option)}
      <span class="text">{option.name}</span>
      <span class="check" aria-hidden="true">{#if option.value === selected}<Icon name="check" />{/if}</span>
    </button>{/each}
</div>

<style>
  .DesignMenu {
    position: absolute;
    z-index: 2;
    inset-inline-end: 0;
    top: calc(100% + var(--menu-offset));
    display: grid;
    gap: var(--space-xs);
    min-width: max(100%, var(--menu-min-width));
    max-width: calc(var(--space-xxxl) * 6);
    max-height: calc(var(--menu-medium-height) * var(--menu-max-visible-items) + var(--menu-padding) * 2);
    overflow-y: auto;
    padding: var(--menu-padding);
    border: var(--size-rim) solid transparent;
    border-radius: var(--menu-radius);
    background: var(--glass-fill);
    color: var(--menu-foreground);
    box-shadow: var(--glass-shadow), var(--menu-shadow);
    animation: open var(--motion-fast) var(--easing-standard);
  }
  .above {
    top: auto;
    bottom: calc(100% + var(--menu-offset));
  }
  .start {
    inset-inline-end: auto;
    inset-inline-start: 0;
  }
  .small {
    --item-height: var(--menu-small-height);
    --item-padding-x: var(--menu-small-padding-x);
    --item-gap: var(--menu-small-gap);
    --item-text-size: var(--menu-small-text-size);
    --item-text-line: var(--menu-small-text-line);
  }
  .medium {
    --item-height: var(--menu-medium-height);
    --item-padding-x: var(--menu-medium-padding-x);
    --item-gap: var(--menu-medium-gap);
    --item-text-size: var(--menu-medium-text-size);
    --item-text-line: var(--menu-medium-text-line);
  }
  .large {
    --item-height: var(--menu-large-height);
    --item-padding-x: var(--menu-large-padding-x);
    --item-gap: var(--menu-large-gap);
    --item-text-size: var(--menu-large-text-size);
    --item-text-line: var(--menu-large-text-line);
  }
  button {
    display: flex;
    align-items: center;
    gap: var(--item-gap);
    min-height: var(--item-height);
    justify-content: flex-start;
    padding: 0 var(--item-padding-x);
    border: 0;
    border-radius: calc(var(--menu-radius) - var(--menu-padding));
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--item-text-size);
    line-height: var(--item-text-line);
    text-align: start;
    white-space: nowrap;
    cursor: pointer;
  }
  button:hover,
  button:focus-visible {
    background: var(--menu-highlight-background);
    color: var(--menu-highlight-foreground);
  }
  button:focus-visible {
    outline-offset: calc(var(--size-focus-ring) * -1);
  }
  .check {
    display: inline-flex;
    flex: none;
    width: var(--size-icon);
    color: var(--color-success);
  }
  .text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @keyframes open {
    from {
      opacity: 0;
      transform: translateY(calc(var(--space-xs) * -1));
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .DesignMenu {
      animation: none;
    }
  }
</style>
