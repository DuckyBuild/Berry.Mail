<script lang="ts">
  import stamp from "../assets/blueberry-stamp.png";
</script>

<img class="StampMark" src={stamp} alt="" />

<style>
  .StampMark {
    display: block;
    flex: none;
    width: auto;
    transform: rotate(-15deg);
    height: calc(var(--space-xl) + var(--space-xs));
  }
</style>
