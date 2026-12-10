<script lang="ts">
  import { berryArt, type Berry } from "./berryArt";
  /** 그릴 베리. 고른 색 테마를 그대로 넘긴다. */
  let { berry = "strawberry", small = false }: { berry?: Berry; small?: boolean } = $props();
</script>

<img class="StampMark" class:small src={berryArt[berry].stamp} alt="" />

<style>
  .StampMark {
    display: block;
    flex: none;
    width: auto;
    transform: rotate(-15deg);
    height: calc(var(--space-xl) + var(--space-xs));
  }
  .StampMark.small {
    height: var(--space-xl);
  }
</style>
