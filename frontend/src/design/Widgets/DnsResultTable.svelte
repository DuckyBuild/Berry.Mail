<script lang="ts">
  import "../dns-table.css";
  let {label, headers, rows}: {label: string; headers: string[]; rows: (string | number)[][]} = $props();
</script>

<div class="dns-table">
  <table aria-label={label}>
    <thead><tr>{#each headers as heading}<th scope="col">{heading}</th>{/each}</tr></thead>
    <tbody>{#each rows as row}<tr>{#each row as value}<td>{value}</td>{/each}</tr>{/each}</tbody>
  </table>
</div>

<style>
  th, td { padding: var(--space-sm) var(--space-md); }
  th { font-size: var(--text-caption-size); }
  td { font-family: var(--font-family-mono); }
</style>
