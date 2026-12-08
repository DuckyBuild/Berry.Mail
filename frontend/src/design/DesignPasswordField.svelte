<script lang="ts">
  import { tick } from "svelte";
  import DesignTextField from "./DesignTextField.svelte";
  import DesignButton from "./DesignButton.svelte";
  let {
    label,
    show,
    hide,
    value = $bindable(""),
    autocomplete,
    disabled = false,
    hint,
  }: {
    label: string;
    show: string;
    hide: string;
    value?: string;
    autocomplete: "current-password" | "new-password";
    disabled?: boolean;
    /** 입력란 아래 작은 안내 글. */
    hint?: string;
  } = $props();
  let revealed = $state(false),
    input = $state<HTMLInputElement>();
  async function toggle() {
    const start = input?.selectionStart,
      end = input?.selectionEnd;
    revealed = !revealed;
    await tick();
    input?.focus();
    if (start != null && end != null) input?.setSelectionRange(start, end);
  }
</script>

<svelte:window onblur={() => (revealed = false)} />
<DesignTextField
  {label}
  {autocomplete}
  {disabled}
  {hint}
  bind:value
  bind:input
  type={revealed ? "text" : "password"}
>
  {#snippet suffix()}<DesignButton
      variant="plain"
      onclick={toggle}
      pressed={revealed}
      label={revealed ? hide : show}
    >
      <svg
        aria-hidden="true"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
      >
        <path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12Z" /><circle
          cx="12"
          cy="12"
          r="3"
        />{#if revealed}<path d="m3 3 18 18" />{/if}
      </svg>
    </DesignButton>{/snippet}
</DesignTextField>

<style>
  svg {
    width: var(--size-icon-large);
    height: var(--size-icon-large);
    stroke-width: var(--size-focus-ring);
    vertical-align: middle;
  }
</style>
