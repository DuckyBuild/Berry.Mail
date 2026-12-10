<script lang="ts">
  import {onMount} from "svelte";
  let scheme=$state<"light"|"dark">("light");
  let frame=$state<HTMLIFrameElement>();
  let height=$state<number>();
  function resize(event:MessageEvent){
    if(event.origin!=="null" || !frame || event.source!==frame.contentWindow)return;
    const message=event.data;
    if(message?.type==="blueberry-mail-frame-height" && Number.isSafeInteger(message.height) && message.height>0)
      height=message.height;
  }
  onMount(()=>{
    const root=document.documentElement;
    const media=matchMedia("(prefers-color-scheme: dark)");
    function sync(){
      // Each theme sets color-scheme to light or dark; without a theme the root allows both and the device decides.
      const chosen=getComputedStyle(root).colorScheme;
      scheme=chosen==="dark"||chosen==="light"?chosen:media.matches?"dark":"light";
    }
    sync();
    const observer=new MutationObserver(sync);
    observer.observe(root,{attributes:true,attributeFilter:["data-theme"]});
    media.addEventListener("change",sync);
    return ()=>{observer.disconnect();media.removeEventListener("change",sync)};
  });
  let {title, html, imageView, composer = false}: {title: string; html: string; imageView?: string; composer?: boolean} = $props();
  const assetBase=window.location.origin+"/assets/mail-frame";
  const policy=$derived("default-src 'none'; base-uri 'none'; form-action 'none'; script-src "+assetBase+"-size.js; style-src "+assetBase+".css"+(composer?" 'unsafe-inline'":""));
  const documentHtml=$derived('<meta name="color-scheme" content="'+scheme+'"><meta http-equiv="Content-Security-Policy" content="'+policy+'"><link rel="stylesheet" href="'+assetBase+'.css"><main>'+html+'</main><script src="'+assetBase+'-size.js"><'+'/script>');
</script>

<svelte:window onmessage={resize}/>
{#key scheme}
{#if imageView}
  <iframe bind:this={frame} style:height={height ? height+"px" : undefined} style:color-scheme={scheme} {title} sandbox="allow-scripts" referrerpolicy="no-referrer" src={imageView}></iframe>
{:else}
  <iframe bind:this={frame} style:height={height ? height+"px" : undefined} style:color-scheme={scheme} {title} sandbox="allow-scripts" referrerpolicy="no-referrer"
    srcdoc={documentHtml}></iframe>
{/if}
{/key}

<style>
  iframe {
    display: block;
    color-scheme: inherit;
    background-color: var(--color-surface-raised);
    width: 100%;
    min-height: calc(var(--size-control) * 6);
    border: 0;
    border-radius: var(--input-radius);
    margin-top: var(--space-xs);
  }
</style>
