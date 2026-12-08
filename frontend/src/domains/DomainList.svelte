<script lang="ts">
  import DomainSummaryCard from "./DomainSummaryCard.svelte";
  import type {DomainSummary} from "../services/domain-directory";
  let {domains, lang, t, disabled, open}: {
    domains: DomainSummary[]; lang: string; t: (key:string)=>string;
    disabled:boolean; open:(domain:DomainSummary)=>void;
  } = $props();

  const key = "blueberry-mail.domain-order";
  function readOrder(): number[] {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(key) ?? "[]");
      return Array.isArray(stored) ? stored.filter(Number.isSafeInteger) : [];
    } catch { return []; }
  }
  let order = $state(readOrder());
  const sorted = $derived.by(() => {
    const rank = new Map(order.map((id, index) => [id, index]));
    return [...domains].sort((a,b) => (rank.get(a.id) ?? Infinity) - (rank.get(b.id) ?? Infinity));
  });
  let dragged = $state<number|null>(null), target = $state<number|null>(null);

  function move(from:number, to:number) {
    const ids = sorted.map(domain => domain.id);
    const start = ids.indexOf(from), end = ids.indexOf(to);
    if (disabled || start < 0 || end < 0 || start === end) return;
    ids.splice(start, 1);
    ids.splice(end, 0, from);
    order = ids;
    try { localStorage.setItem(key, JSON.stringify(ids)); } catch { /* Session-only ordering. */ }
  }
  function finish() { dragged = target = null; }
</script>

<div class="domain-list">
  {#each sorted as domain, index (domain.id)}
    <DomainSummaryCard {domain} {lang} {t} {disabled} open={()=>open(domain)}
      reorderable={!disabled && sorted.length > 1} highlighted={target === domain.id && dragged !== target}
      dragstart={event=>{
        const card = event.currentTarget.closest(".DomainSummaryCard")!;
        const rect = card.getBoundingClientRect();
        if (!event.dataTransfer) return;
        dragged = domain.id;
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("application/x-blueberry-domain", String(domain.id));
        event.dataTransfer.setDragImage(card, event.clientX - rect.left, event.clientY - rect.top);
      }}
      dragover={event=>{
        if (dragged === null || disabled) return;
        event.preventDefault();
        target = domain.id;
        if(event.dataTransfer) event.dataTransfer.dropEffect = "move";
      }}
      drop={event=>{
        if (dragged === null) return;
        event.preventDefault();
        move(dragged, domain.id);
        finish();
      }}
      dragend={finish}
      keydown={event=>{
        if (!event.altKey || !["ArrowLeft","ArrowRight","ArrowUp","ArrowDown"].includes(event.key)) return;
        event.preventDefault();
        const next = sorted[index + (["ArrowLeft","ArrowUp"].includes(event.key) ? -1 : 1)];
        if (next) move(domain.id, next.id);
      }}/>
  {/each}
</div>
