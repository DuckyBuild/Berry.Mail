<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon, { type IconName } from "./DesignIcon.svelte";
  let {
    children,
    tone = "neutral",
    icon,
  }: {
    children: Snippet;
    /** active는 진행 중(발송 중 등)인 상태다. */
    tone?: "neutral" | "success" | "warning" | "danger" | "active";
    /** 글 앞에 놓는 아이콘. 배지 글이 뜻을 전하므로 장식이다. */
    icon?: IconName;
  } = $props();
</script>

<!-- 옅은 색으로 채운 알약. 뜻은 글이 전하고, 색과 아이콘은 거든다. -->
<span class="DesignBadge {tone}">{#if icon}<Icon name={icon} />{/if}{@render children()}</span>

<style>
  .DesignBadge {
    display: inline-flex;
    align-items: center;
    gap: var(--space-xs);
    min-height: calc(var(--space-xl) + var(--space-xs));
    padding: 0 var(--space-md);
    border: var(--size-rim) solid transparent;
    border-radius: var(--radius-full);
    background: var(--badge-fill);
    box-shadow: var(--glass-shadow-flat);
    color: var(--badge-foreground);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    font-weight: var(--text-body-bold-weight);
    white-space: nowrap;
  }
  /* 상태마다 블루베리 색 상자 하나: 진행은 남색, 성공은 잎 초록, 실패는 베리 분홍. */
  .neutral {
    --badge-fill: var(--glass-fill);
    --badge-foreground: var(--color-on-neutral-soft);
  }
  .active {
    --badge-fill: var(--tint-berry);
    --badge-foreground: var(--color-berry-ink);
  }
  .success {
    --badge-fill: var(--tint-leaf);
    --badge-foreground: var(--color-leaf-ink);
  }
  .warning {
    --badge-fill: var(--tint-plum);
    --badge-foreground: var(--color-plum-ink);
  }
  .danger {
    --badge-fill: var(--tint-pink);
    --badge-foreground: var(--color-pink-ink);
  }
</style>
