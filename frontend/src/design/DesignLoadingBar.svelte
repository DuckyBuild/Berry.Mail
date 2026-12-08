<script lang="ts">
  import { onMount } from "svelte";
  import stamp from "./assets/blueberry-stamp.png";
  let { label }: { label: string } = $props();
  let overlay: HTMLDivElement;
  onMount(() => overlay.showPopover?.());
  const clip = $props.id();
</script>

<div class="loader" popover="manual" bind:this={overlay} role="progressbar" aria-label={label}>
  <svg viewBox="24 29 156 183" aria-hidden="true">
    <defs>
      <clipPath id={clip}>
        <path d="M32 44 C52 49 55 28 88 34 C111 37 119 58 120 74 C128 70 134 48 143 54 Q148 58 140 66 Q128 77 128 99 L138 91 143 99 152 99 155 106 164 109 158 115 C183 125 182 155 168 176 C155 195 134 198 116 184 C102 212 66 217 43 196 C21 177 24 140 43 120 Q54 110 67 107 L72 101 79 108 89 108 99 101 96 113 Q103 106 117 104 Q121 90 124 80 Q109 97 100 111 L89 108 Q98 94 111 80 C78 108 46 94 32 44Z"/>
      </clipPath>
    </defs>
    <image href={stamp} width="256" height="256" clip-path={"url(#" + clip + ")"}/>
  </svg>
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
  svg { width: var(--space-xxxl); }
  .track { width: var(--space-xxxl); height: var(--space-xs); overflow: hidden;
    border-radius: var(--radius-full); background: var(--color-border); }
  .track span { display: block; width: 40%; height: 100%; border-radius: inherit;
    background: var(--color-primary); animation: travel calc(var(--motion-slow) * 3) ease-in-out infinite alternate; }
  @keyframes travel { to { transform: translateX(150%); } }
  @media (prefers-reduced-motion: reduce) { .track span { width: 100%; animation: none; } }
</style>
