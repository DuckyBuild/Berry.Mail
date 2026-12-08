<script lang="ts">
  import {getPageTitle} from "./pageTitle";
  import HeadingLabel from "./HeadingLabel.svelte";
  import type { IconName } from "../DesignIcon.svelte";
  let {title, icon="list"}:{title:string; icon?:IconName}=$props();
  const page=getPageTitle();
  $effect(()=>{
    if(page.placement()==="header"){
      page.show(title);
      return ()=>page.show("");
    }
  });
</script>
{#if page.placement()==="section"}<h2><HeadingLabel {icon} text={title}/></h2>
{:else if page.placement()==="page"}<h1><HeadingLabel {icon} text={title}/></h1>{/if}
