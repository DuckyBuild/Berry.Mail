<script lang="ts">
  import { onMount } from "svelte";
  /** label: 스크린 리더 이름, image: 진행 막대 위에 띄울 그림(투명 배경 PNG 등). */
  let { label, image }: { label: string; image: string } = $props();
  let overlay: HTMLDivElement;
  onMount(() => overlay.showPopover?.());
</script>

<div class="loader" popover="manual" bind:this={overlay} role="progressbar" aria-label={label}>
  <img src={image} alt="" />
  <div class="track"><span></span></div>
</div>

<style>
  .loader {
    position: fixed;
    inset: 0;
    margin: 0;
    padding: 0;
    border: 0;
    width: auto;
    height: auto;
    background: color-mix(in srgb, var(--color-background) 55%, transparent);
    z-index: 10;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--space-sm);
  }
  img { display: block; width: var(--space-xxxl); height: auto; }
  .track { width: var(--space-xxxl); height: var(--space-xs); overflow: hidden;
    border-radius: var(--radius-full); background: var(--color-border); }
  .track span { display: block; width: 40%; height: 100%; border-radius: inherit;
    background: var(--color-primary); animation: travel calc(var(--motion-slow) * 3) ease-in-out infinite alternate; }
  @keyframes travel { to { transform: translateX(150%); } }
  @media (prefers-reduced-motion: reduce) { .track span { width: 100%; animation: none; } }
</style>
