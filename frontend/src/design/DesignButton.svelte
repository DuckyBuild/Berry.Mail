<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon, { type IconName } from "./DesignIcon.svelte";
  let {
    children,
    variant = "primary",
    size = "medium",
    type = "button",
    disabled = false,
    onclick,
    onmousedown,
    expanded,
    pressed,
    label,
    icon,
    destructive = false,
    iconOnCompact = false,
    showDesktopIcon = false,
    width = "hug",
  }: {
    /** 없으면 아이콘만 있는 단추다. 이때 label(스크린 리더 이름)이 필요하다. */
    children?: Snippet;
    variant?: "primary" | "secondary" | "plain" | "danger";
    size?: "small" | "medium" | "large";
    type?: "submit" | "button";
    disabled?: boolean;
    onmousedown?: (e: MouseEvent) => void;
    onclick?: (e: MouseEvent) => void;
    expanded?: boolean;
    pressed?: boolean;
    label?: string;
    /** 글 앞에 놓는 아이콘. */
    icon?: IconName;
    /** plain 단추를 지우기·취소 같은 되돌릴 수 없는 동작으로 그린다(danger 글자색). */
    destructive?: boolean;
    /** 좁은 화면(600 이하)에서는 글을 숨기고 테두리 없는 아이콘 단추로 그린다. 글은 스크린 리더 이름으로 남는다. */
    iconOnCompact?: boolean;
    showDesktopIcon?: boolean;
    /** hug는 내용만큼, fill은 부모 너비를 채운다. */
    width?: "hug" | "fill";
  } = $props();
</script>

<button
  class="DesignButton {variant} {size}"
  class:destructive
  class:iconOnCompact
  class:showDesktopIcon
  class:fill={width === "fill"}
  class:textual={!!children}
  {type}
  {disabled}
  {onclick}
  {onmousedown}
  aria-expanded={expanded}
  aria-pressed={pressed}
  aria-label={label}
  title={children ? undefined : label}
>
  {#if icon}<Icon name={icon} />{/if}
  {#if children}<span class="label">{@render children()}</span>{/if}
</button>

<style>
  button {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--button-gap);
    min-height: var(--button-height);
    min-width: var(--button-height);
    padding: var(--space-xs) var(--button-padding-x);
    border: var(--button-border-width) solid var(--button-edge);
    border-radius: var(--button-radius);
    background: var(--button-background);
    color: var(--button-text);
    font: inherit;
    font-size: var(--button-text-size);
    line-height: var(--button-text-line);
    font-weight: var(--text-body-bold-weight);
    max-width: 100%;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--easing-standard);
  }
  .fill {
    width: 100%;
  }
  /* 글은 한 줄이고 넘치면 끝을 …로 줄인다. */
  .label {
    display: block;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* 보이는 높이가 작아도 누르는 영역은 hitTouch까지 넓힌다. */
  button::after {
    content: "";
    position: absolute;
    inset-inline: 0;
    top: 50%;
    height: max(100%, var(--size-hit-touch));
    transform: translateY(-50%);
  }
  /* hover·누름은 글자색을 상태 불투명도로 겹친다. */
  button::before {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    background: currentColor;
    opacity: 0;
    pointer-events: none;
    transition: opacity var(--motion-fast) var(--easing-standard);
  }
  button:hover:not(:disabled)::before {
    opacity: var(--state-hover);
  }
  button:active:not(:disabled)::before {
    opacity: var(--state-pressed);
  }
  button:disabled {
    opacity: var(--state-disabled);
    cursor: wait;
  }
  .small {
    --button-height: var(--button-small-height);
    --button-padding-x: var(--button-small-padding-x);
    --button-gap: var(--button-small-gap);
    --button-text-size: var(--button-small-text-size);
    --button-text-line: var(--button-small-text-line);
  }
  /* 표·목록 행 안의 작은 단추는 굵게 쓰지 않는다. */
  .small {
    font-weight: var(--text-body-weight);
  }
  .medium {
    --button-height: var(--button-medium-height);
    --button-padding-x: var(--button-medium-padding-x);
    --button-gap: var(--button-medium-gap);
    --button-text-size: var(--button-medium-text-size);
    --button-text-line: var(--button-medium-text-line);
  }
  .large {
    --button-height: var(--button-large-height);
    --button-padding-x: var(--button-large-padding-x);
    --button-gap: var(--button-large-gap);
    --button-text-size: var(--button-large-text-size);
    --button-text-line: var(--button-large-text-line);
  }
  .primary {
    --button-background: var(--button-primary-background);
    --button-text: var(--button-primary-foreground);
    --button-edge: var(--button-primary-border);
    --button-border-width: var(--button-primary-border-width);
  }
  /* 주 단추는 위가 밝은 베리색 판에 아래로 진해지는 테두리를 두른다. */
  .primary:not(.iconOnCompact) {
    border: var(--size-rim) solid transparent;
    background: var(--primary-fill);
    box-shadow: 0 var(--space-sm) var(--space-lg) calc(var(--space-sm) * -1) var(--color-glass-shade);
  }
  .secondary {
    box-shadow: var(--glass-shadow-flat);
  }
  .secondary {
    --button-background: var(--button-secondary-background);
    --button-text: var(--button-secondary-foreground);
    --button-edge: var(--button-secondary-border);
    --button-border-width: var(--button-secondary-border-width);
  }
  .plain {
    --button-background: var(--button-plain-background);
    --button-text: var(--color-text-secondary);
    --button-edge: var(--button-plain-border);
    --button-border-width: var(--button-plain-border-width);
    --button-padding-x: var(--space-sm);
  }
  .plain.destructive {
    --button-text: var(--color-danger);
  }
  .danger {
    --button-background: var(--button-danger-background);
    --button-text: var(--button-danger-foreground);
    --button-edge: var(--button-danger-border);
    --button-border-width: var(--button-danger-border-width);
  }
  /* 넓은 화면은 글만, 좁은 화면은 아이콘만 보인다. */
  @media (min-width: 601px) {
    .iconOnCompact.textual:not(.showDesktopIcon) :global(.DesignIcon) {
      display: none;
    }
  }
  @media (max-width: 600px) {
    .iconOnCompact {
      --button-height: var(--size-hit-touch);
      --button-background: var(--color-transparent);
      --button-edge: var(--color-transparent);
      --button-text: var(--color-text);
      padding: 0;
    }
    .iconOnCompact .label {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    button,
    button::before {
      transition: none;
    }
  }
</style>
