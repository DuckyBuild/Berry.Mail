<script lang="ts">
  import type { Snippet } from "svelte";
  import Card from "../DesignCard.svelte";
  import StampMark from "./StampMark.svelte";
  import type { Berry } from "./berryArt";
  let {
    brand,
    berry,
    title,
    description,
    notice,
    error,
    children,
  }: {
    /** 카드 위에 로고와 함께 놓는 제품 이름. */
    brand: string;
    /** 로고로 그릴 베리(고른 색 테마). */
    berry?: Berry;
    title: string;
    /** 제목 아래 한 줄 안내. */
    description?: string;
    /** 알림(예: 비밀번호를 바꿔 다시 로그인해야 함). 스크린 리더에 상태로 알린다. */
    notice?: string;
    /** 실패 문구. 스크린 리더에 바로 알린다. */
    error?: string;
    /** 입력란과 단추(보통 form 하나). */
    children: Snippet;
  } = $props();
</script>

<!-- 로그인 전 화면 틀: 가운데에 로고와 제품 이름, 그 아래 제목·안내·입력을 담은 카드 하나. -->
<div class="AuthPanel">
  <div class="brand"><StampMark {berry} /><span>{brand}</span></div>
  <Card>
    <div class="heading">
      <h1>{title}</h1>
      {#if description}<p>{description}</p>{/if}
    </div>
    {#if notice}<p class="notice" role="status">{notice}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {@render children()}
  </Card>
</div>

<style>
  .AuthPanel {
    display: grid;
    gap: var(--space-xl);
    width: min(100%, calc(var(--space-xxxl) * 8 + var(--space-lg)));
    margin: var(--space-xxl) auto 0;
  }
  .brand {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-sm);
    min-width: 0;
    font-size: var(--text-title-size);
    line-height: var(--text-title-line);
    font-weight: var(--text-title-weight);
  }
  .brand span {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .heading {
    display: grid;
    gap: var(--space-xs);
  }
  h1 {
    margin: 0;
    font-size: var(--text-headline-size);
    line-height: var(--text-headline-line);
    font-weight: var(--text-headline-weight);
  }
  p {
    margin: 0;
    color: var(--color-text-secondary);
    word-break: keep-all;
  }
  .notice,
  .error {
    padding: var(--space-sm) var(--space-md);
    border-radius: var(--radius-md);
    color: var(--color-text);
    background: var(--color-surface);
  }
  .error {
    color: var(--color-on-danger-soft);
    background: var(--color-danger-soft);
  }
  @media (max-width: 600px) {
    .AuthPanel {
      gap: var(--space-lg);
      margin-top: var(--space-lg);
    }
  }
</style>
