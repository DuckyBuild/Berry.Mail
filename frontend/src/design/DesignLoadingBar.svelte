<script lang="ts">
  let { label }: { label: string } = $props();
</script>

<div class="track" role="progressbar" aria-label={label}>
  <span></span>
</div>

<style>
  .track {
    position: absolute;
    inset: auto 0 0;
    height: var(--space-xs);
    overflow: hidden;
    pointer-events: none;
    background: var(--color-divider);
  }
  span {
    display: block;
    width: 40%;
    height: 100%;
    background: var(--color-primary);
    animation: travel calc(var(--motion-slow) * 3) ease-in-out infinite alternate;
  }
  @keyframes travel {
    to { transform: translateX(150%); }
  }
  @media (prefers-reduced-motion: reduce) {
    span { width: 100%; animation: none; }
  }
</style>
