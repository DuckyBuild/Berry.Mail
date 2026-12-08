<script module lang="ts">
  export type AuditEvent = { id: number; occurred: number; actor: string; action: string; subject: string };
</script>
<script lang="ts">
  let {events,lang,t}: { events: AuditEvent[]; lang: string; t: (key:string)=>string } = $props();
</script>
<ol class="AuditEvents">
  {#each events as event (event.id)}
    {@const date = new Date(event.occurred * 1000)}
    <li>
      <span class="what">{event.actor} · <strong>{t("audit_" + event.action)}</strong> · {event.subject}</span>
      <time datetime={date.toISOString()}>{date.toLocaleString(lang)}</time>
    </li>
  {/each}
</ol>

<style>
  .AuditEvents {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: baseline;
    gap: var(--space-sm);
    padding-block: var(--space-md);
    border-top: var(--size-border) solid var(--color-border);
    font-size: var(--text-body-size);
    line-height: var(--text-body-line);
  }
  strong {
    color: var(--color-text);
    font-weight: var(--text-body-bold-weight);
  }
  .what {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--color-text-secondary);
  }
  time {
    white-space: nowrap;
    text-align: end;
    font-family: var(--font-family-mono);
    font-size: var(--text-caption-size);
    line-height: var(--text-caption-line);
    color: var(--color-text-secondary);
    font-variant-numeric: tabular-nums;
  }
</style>
