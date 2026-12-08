<script lang="ts">
  import { tick } from "svelte";
  import type {Snippet} from "svelte";
  import DesignButton from "./DesignButton.svelte";
  import DesignMenu from "./DesignMenu.svelte";
  import Icon, {type IconName} from "./DesignIcon.svelte";
  let {
    options,
    optionIcon,
    compactIcon,
    displayValue,
    selected,
    label,
    change,
    disabled = false,
    size = "medium",
    variant = "field",
  }: {
    optionIcon?: Snippet<[{value:string;name:string}]>;
    options: { value: string; name: string }[];
    compactIcon?: IconName;
    displayValue?: string;
    selected: string;
    label: string;
    change: (s: string) => void;
    disabled?: boolean;
    size?: "small" | "medium" | "large";
    /** field: 테두리 있는 선택 칸, quiet: 테두리 없는 작은 선택기(머리글용). */
    variant?: "field" | "quiet";
  } = $props();
  let open = $state(false),
    root: HTMLDivElement;
  async function close() {
    open = false;
    await tick();
    root.querySelector("button")?.focus();
  }
</script>

<svelte:window
  onpointerdown={(e) => {
    if (!root.contains(e.target as Node)) open = false;
  }}
  onfocusin={(e) => {
    if (!root.contains(e.target as Node)) open = false;
  }}
/>
<div class="DesignDropdownButton {variant}" class:compactIcon={!!compactIcon} bind:this={root}>
  <DesignButton
    {disabled}
    variant={variant === "field" ? "secondary" : "plain"}
    {size}
    expanded={open}
    {label}
    onclick={() => (open = !open)}
  >
    {#if compactIcon}<span class="mobile-icon"><Icon name={compactIcon}/></span>{/if}
    {@const activeOption = options.find(o=>o.value===selected)}
    {#if activeOption}{@render optionIcon?.(activeOption)}{/if}
    <span class="value">{displayValue ?? activeOption?.name}</span>
    <span class="chevron" class:open><Icon name="chevronDown" /></span>
  </DesignButton>
  {#if open}<DesignMenu
      {options}
      {optionIcon}
      {selected}
      {size}
      {label}
      {close}
      choose={(v) => {
        change(v);
        close();
      }}
    />{/if}
</div>

<style>
  .DesignDropdownButton {
    position: relative;
    flex: none;
  }
  .mobile-icon {display:none;}
  @media(max-width:600px){
    .compactIcon .value,.compactIcon .chevron {display:none;}
    .compactIcon .mobile-icon {display:grid;place-items:center;width:100%;}
  }
  .field {
    min-width: calc(var(--space-xxxl) * 4);
  }
  .DesignDropdownButton > :global(.DesignButton) {
    justify-content: space-between;
    width: 100%;
    font-weight: var(--text-body-weight);
  }
  .field > :global(.DesignButton) {
    padding-inline: var(--input-medium-padding-x);
    border-color: var(--input-border);
    background: var(--input-background);
    color: var(--color-text);
  }
  .DesignDropdownButton > :global(.DesignButton) > :global(.label) {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-sm);
    width: 100%;
  }
  .value {
    flex: 1;
    min-width: 0;
    text-align: start;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chevron {
    display: inline-flex;
    color: var(--color-text-secondary);
    transition: transform var(--motion-fast) var(--easing-standard);
  }
  .chevron.open {
    transform: rotate(180deg);
  }
  @media (prefers-reduced-motion: reduce) {
    .chevron {
      transition: none;
    }
  }
</style>
