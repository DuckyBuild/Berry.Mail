<script lang="ts">
  let {
    label,
    value = $bindable(""),
    rows = 12,
    disabled = false,
  }: {
    label: string;
    value?: string;
    rows?: number;
    disabled?: boolean;
  } = $props();
</script>

<label>{label}<textarea {rows} bind:value {disabled}></textarea></label>

<style>
  label,
  textarea {
    display: block;
    width: 100%;
  }
  textarea {
    padding: var(--space-md);
    margin-top: var(--space-xs);
    font: inherit;
    color: var(--color-text);
    background: var(--input-background);
    resize: vertical;
    border: var(--input-border-width) solid var(--input-border);
    border-radius: var(--input-radius);
  }
  /* iOS Safari는 16px보다 작은 입력란에 초점이 가면 화면을 확대한다. 터치 기기에서만 키운다. */
  @media (any-pointer: coarse), (max-width: 600px) {
    textarea {
      font-size: var(--text-input-touch-size);
      line-height: var(--text-input-touch-line);
    }
  }
</style>
