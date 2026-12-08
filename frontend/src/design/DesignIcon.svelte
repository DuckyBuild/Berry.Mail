<script module lang="ts">
  /** 프로젝트 아이콘 세트. 24×24 격자, 선 굵기 1.75로 통일한다. */
  const paths = {
    wand: "M3 18l11-11 3 3L6 21zM11 10l3 3M6 3v4M4 5h4M19 2v4M17 4h4M20 13v4M18 15h4",
    overview: "M3 3h7v9H3zM14 3h7v5h-7zM14 12h7v9h-7zM3 16h7v5H3z",
    appearance: "M12 3a9 9 0 1 0 0 18a9 9 0 0 0 0-18M12 3v18M15 5v14M18 8v8",
    domains: "M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20M2 12h20M12 2a15 15 0 0 1 0 20M12 2a15 15 0 0 0 0 20",
    queue: "M3 3v18h18M7 15l4-4 3 3 5-6",
    audit: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13h8M8 17h5",
    mailbox: "M4 6h16v12H4zM4 7l8 6 8-6",
    security: "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10",
    rules: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6",
    signOut: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9",
    backups: "M3 4h18v5H3zM5 9v10a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9M10 13h4",
    chevronDown: "M6 9l6 6 6-6",
    chevronLeft: "M15 18l-6-6 6-6",
    chevronRight: "M9 18l6-6-6-6",
    check: "M20 6L9 17l-5-5",
    accounts: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 3a4 4 0 1 0 0 8a4 4 0 1 0 0-8M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75",
    pause: "M8 5v14M16 5v14",
    play: "M7 4l13 8-13 8z",
    limits: "M12 14l4-4M3.34 19a10 10 0 1 1 17.32 0",
    admins: "M15 7a3 3 0 1 0 0 0.01M10.5 11.5L3 19v2h3v-2h2v-2h2l1.5-1.5M15 4a4 4 0 1 1 0 8a4 4 0 1 1 0-8",
    aliases: "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-3.92 7.94",
    dns: "M3 4h18v6H3zM3 14h18v6H3zM7 7h.01M7 17h.01",
    more: "M5 10.75a1.25 1.25 0 1 0 0 2.5a1.25 1.25 0 1 0 0-2.5M12 10.75a1.25 1.25 0 1 0 0 2.5a1.25 1.25 0 1 0 0-2.5M19 10.75a1.25 1.25 0 1 0 0 2.5a1.25 1.25 0 1 0 0-2.5",
    close: "M18 6L6 18M6 6l12 12",
    copy: "M8 8h12v13H8zM16 8V3H3v13h5",
    download: "M12 3v12m-5-5 5 5 5-5M4 16v5h16v-5",
    search: "M11 3a8 8 0 1 0 0 16a8 8 0 1 0 0-16M21 21l-4.3-4.3",
    refresh: "M21 12a9 9 0 1 1-3-6.7L21 8M21 3v5h-5",
    clock: "M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20M12 6v6l4 2",
    list: "M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01",
    alignLeft: "M3 5h18M3 10h10M3 15h18M3 20h10",
    alignCenter: "M3 5h18M7 10h10M3 15h18M7 20h10",
    alignRight: "M3 5h18M11 10h10M3 15h18M11 20h10",
    compose: "M4 20l4-1 12-12-3-3L5 16zM14 7l3 3",
    reply: "M10 5l-7 6 7 6M3 11h10c5 0 8 3 8 8",
    trash: "M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7M14 10v7",
    send: "M22 2L11 13M22 2l-7 20-4-9-9-4z",
    connections: "M9 3h6v5H9zM3 16h6v5H3zM15 16h6v5h-6zM12 8v4M6 16v-4h12v4",
    monitor: "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2M8 21h8M12 17v4",
  } as const;
  export type IconName = keyof typeof paths;
</script>

<script lang="ts">
  let { name, large = false }: { name: IconName; large?: boolean } = $props();
</script>

<svg class="DesignIcon" class:large viewBox="0 0 24 24" aria-hidden="true">
  <path d={paths[name]} />
</svg>

<style>
  .DesignIcon {
    flex: none;
    width: var(--size-icon);
    height: var(--size-icon);
    fill: none;
    stroke: currentColor;
    stroke-width: 1.75;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .large {
    width: var(--size-icon-large);
    height: var(--size-icon-large);
  }
</style>
