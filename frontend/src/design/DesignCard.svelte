<script lang="ts">
  import HeadingLabel from "./Widgets/HeadingLabel.svelte";
  import type { IconName } from "./DesignIcon.svelte";
  import type { Snippet } from "svelte";
  let {
    title,
    icon = "list",
    children,
    actions,
    wide = false,
    subtitle,
    footer,
    flush = false,
    borderless = false,
    transparent = false,
    plainOnCompact = false,
    tone,
  }: {
    title?: string;
    icon?: IconName;
    children: Snippet;
    actions?: Snippet;
    wide?: boolean;
    subtitle?: string;
    /** 카드 바닥 줄(쪽 넘김, 덧붙임 글 등). 위에 구분선이 있다. */
    footer?: Snippet;
    /** 본문 여백을 없앤다. 줄마다 가장자리까지 구분선을 긋는 목록·표에 쓴다. */
    flush?: boolean;
    borderless?: boolean;
    transparent?: boolean;
    /** 좁은 화면(600 이하)에서는 테두리·배경 없이 내용만 놓는다. 안쪽 항목이 각자 카드일 때 쓴다. */
    plainOnCompact?: boolean;
    /** 색 상자. 없으면 흰 유리 상자다. 기능을 색으로 묶을 때 쓰고, 글은 그 색의 진한 글자색을 쓴다. */
    tone?: "berry" | "leaf" | "plum" | "pink";
  } = $props();
  const id = $props.id();
</script>

<svelte:element this={title ? "section" : "div"} class="DesignCard {tone ?? ''}" class:wide class:borderless class:transparent class:plainOnCompact aria-labelledby={title ? id : undefined}>
  {#if title || actions}
  <div class="head">
    <div class="heading">
      {#if title}<h2 {id}><HeadingLabel {icon} text={title}/></h2>{/if}
      {#if subtitle}<span class="subtitle">{subtitle}</span>{/if}
    </div>
    {#if actions}<div class="tools">{@render actions()}</div>{/if}
  </div>
  {/if}
  <div class="body" class:flush>{@render children()}</div>
  {#if footer}<div class="footer">{@render footer()}</div>{/if}
</svelte:element>

<style>
  .DesignCard {
    display: grid;
    align-content: start;
    min-width: 0;
    background: var(--glass-fill);
    color: var(--color-text);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-xxxl);
    box-shadow: var(--glass-shadow);
  }
  .DesignCard.transparent {
    background: transparent;
  }
  .DesignCard.borderless {
    border: 0;
    box-shadow: none;
  }
  .berry { background: var(--tint-berry); }
  .leaf { background: var(--tint-leaf); }
  .plum { background: var(--tint-plum); }
  .pink { background: var(--tint-pink); }
  .wide {
    grid-column: 1 / -1;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-sm);
    padding: var(--space-xl) var(--space-xl) 0;
  }
  .heading {
    display: grid;
    gap: var(--space-xs);
    min-width: 0;
  }
  h2 {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-title-size);
    line-height: var(--text-title-line);
    font-weight: var(--text-title-weight);
  }
  .subtitle {
    word-break: keep-all;
    color: var(--color-text-secondary);
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-sm);
  }
  .body {
    display: grid;
    align-content: start;
    gap: var(--space-lg);
    min-width: 0;
    padding: var(--space-lg) var(--space-xl) var(--space-xl);
  }
  /* 머리줄이 없는 카드는 위 여백도 옆과 같다. */
  .body:first-child:not(.flush) {
    padding-top: var(--space-xl);
  }
  .body.flush {
    gap: 0;
    padding: 0;
  }
  .head + .body.flush {
    padding-top: var(--space-md);
  }
  .footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-sm);
    padding: var(--space-md) var(--space-xl);
    border-top: var(--size-border) solid var(--color-divider);
    color: var(--color-text-secondary);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
  }
  /* 좁은 화면은 모서리와 안쪽 여백을 한 단계 줄이고, 부제는 작은 글로 쓴다. */
  @media (max-width: 600px) {
    .DesignCard {
      border-radius: var(--radius-xxl);
    }
    .head {
      padding: var(--space-lg) var(--space-lg) 0;
      align-items: center;
    }
    .subtitle {
      font-size: var(--text-caption-size);
      line-height: var(--text-caption-line);
    }
    .body {
      padding: var(--space-md) var(--space-lg) var(--space-lg);
    }
    .body:first-child:not(.flush) {
      padding-top: var(--space-lg);
    }
    .footer {
      padding-inline: var(--space-lg);
    }
    .plainOnCompact {
      background: transparent;
      border: 0;
      border-radius: 0;
      box-shadow: none;
    }
    .plainOnCompact > .footer {
      padding-inline: 0;
    }
  }
</style>
