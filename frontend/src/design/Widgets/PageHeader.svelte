<script lang="ts">
  import type { Snippet } from "svelte";
  let {
    title,
    description,
    actions,
    compactDescription = true,
  }: {
    title: string;
    /** 제목 아래 한 줄 설명. */
    description?: string;
    /** 제목 줄 오른쪽 끝(좁은 화면은 아래)에 두는 단추들. */
    actions?: Snippet;
    /** false면 좁은 화면(600 이하)에서 설명을 숨긴다. 제목과 동작만으로 충분한 목록 화면에 쓴다. */
    compactDescription?: boolean;
  } = $props();
</script>

<!-- 기능 화면 머리말: 왼쪽에 제목과 한 줄 설명, 오른쪽에 화면 동작. 모든 기능 화면이 같은 틀을 쓴다. -->
<header class="PageHeader" class:quiet={!compactDescription}>
  <div class="heading">
    <h1>{title}</h1>
    {#if description}<p>{description}</p>{/if}
  </div>
  {#if actions}<div class="actions">{@render actions()}</div>{/if}
</header>

<style>
  .PageHeader {
    display: flex;
    align-items: flex-end;
    gap: var(--space-sm) var(--space-lg);
    min-width: 0;
  }
  .heading {
    flex: 1;
    display: grid;
    gap: var(--space-xs);
    min-width: 0;
  }
  h1 {
    margin: 0;
    overflow-wrap: anywhere;
    font-size: var(--text-display-size);
    line-height: var(--text-display-line);
    font-weight: var(--text-display-weight);
  }
  p {
    margin: 0;
    color: var(--color-text-secondary);
    word-break: keep-all;
  }
  .actions {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--space-sm);
  }
  /* 좁은 화면은 첫 줄에 제목과 동작 단추, 그 아래에 설명을 화면 너비로 놓는다. */
  @media (max-width: 600px) {
    .PageHeader {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto;
      align-items: center;
      row-gap: var(--space-xs);
    }
    .heading {
      display: contents;
    }
    h1 {
      grid-area: 1 / 1;
    }
    .actions {
      grid-area: 1 / 2;
    }
    p {
      grid-column: 1 / -1;
    }
    .quiet p {
      display: none;
    }
  }
</style>
