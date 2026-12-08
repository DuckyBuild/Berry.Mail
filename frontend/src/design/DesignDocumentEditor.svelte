<script lang="ts">
  import {onMount,tick} from "svelte";
  import Button from "./DesignButton.svelte";
  import Dropdown from "./DesignDropdownButton.svelte";
  import Icon, {type IconName} from "./DesignIcon.svelte";
  let {t,initialQuote,disabled=false,text=$bindable(""),html=$bindable("")}:{
    t:(key:string)=>string;initialQuote?:string;disabled?:boolean;text?:string;html?:string
  }=$props();
  let editor:HTMLDivElement;
  let selection:Range|undefined;
  let level=$state("p"),pressed=$state<string[]>([]);
  const commands=[
    ["bold","formatBold","B"],["italic","formatItalic","I"],["underline","formatUnderline","U"],
    ["strikeThrough","formatStrike","S"],["insertUnorderedList","formatList","list"],
    ["justifyLeft","formatLeft","alignLeft"],["justifyCenter","formatCenter","alignCenter"],["justifyRight","formatRight","alignRight"]
  ] as const;
  const levels=$derived([{value:"p",name:t("paragraphStyle")},...[1,2,3,4,5].map(n=>({value:"h"+n,name:t("formatHeadingLevel").replace("{level}",String(n))}))]);
  onMount(()=>{
    if(initialQuote===undefined)return;
    const first=document.createElement("p"),quote=document.createElement("blockquote");
    first.append(document.createElement("br"));
    for(const [index,line] of initialQuote.split(/\r?\n/).entries()){
      if(index)quote.append(document.createElement("br"));
      quote.append(line);
    }
    const separator=document.createElement("p");
    separator.textContent="------ Reply -----";
    editor.replaceChildren(first,separator,quote);update();
    selection=document.createRange();selection.setStart(first,0);selection.collapse(true);
  });
  function remember(){
    const sel=getSelection();
    if(!sel?.rangeCount||!editor?.contains(sel.anchorNode)||!editor.contains(sel.focusNode))return;
    selection=sel.getRangeAt(0).cloneRange();
    const tag=document.queryCommandValue("formatBlock").toLowerCase();
    level=/^h[1-5]$/.test(tag)?tag:"p";
    pressed=commands.filter(([cmd])=>document.queryCommandState(cmd)).map(([cmd])=>cmd);
  }
  function update(){
    text=editor.innerText;
    const copy=editor.cloneNode(true) as HTMLElement;
    for(const node of copy.querySelectorAll<HTMLElement>("[style]")){
      const align=node.style.textAlign;
      if(["left","center","right"].includes(align))node.setAttribute("align",align);
    }
    html=copy.innerHTML;
    remember();
  }
  const alignments:Record<string,string>={justifyLeft:"left",justifyCenter:"center",justifyRight:"right"};
  const blocks="p,div,h1,h2,h3,h4,h5,h6,li,pre,blockquote";
  function alignSelection(sel:Selection,align:string){
    if(!sel.rangeCount)return;
    const element=(node:Node|null)=>node instanceof Element?node:node?.parentElement;
    const blockAt=(node:Node|null)=>element(node)?.closest(blocks);
    // A fresh contenteditable can contain bare text without a paragraph.
    if(blockAt(sel.anchorNode)===editor || blockAt(sel.focusNode)===editor){
      document.execCommand("formatBlock",false,"p");
    }
    const range=sel.getRangeAt(0);
    const targets=range.collapsed?[blockAt(sel.anchorNode)]:
      [...editor.querySelectorAll(blocks)].filter(block=>range.intersectsNode(block));
    for(const block of targets){
      if(block instanceof HTMLElement && block!==editor && editor.contains(block)){
        block.setAttribute("align",align);
        block.style.textAlign=align;
      }
    }
  }
  async function apply(cmd:string,value?:string){
    const saved=selection?.cloneRange();
    await tick();
    editor.focus();
    const sel=getSelection();
    if(sel&&saved&&editor.contains(saved.commonAncestorContainer)){
      sel.removeAllRanges();sel.addRange(saved);
    }
    document.execCommand("styleWithCSS",false,"false");
    if(sel && alignments[cmd])alignSelection(sel,alignments[cmd]);
    else document.execCommand(cmd,false,value);
    update();
  }
  function shortcut(e:InputEvent){
    if(e.isComposing||e.inputType!=="insertText"||e.data!==" ")return;
    const sel=getSelection();
    if(!sel?.rangeCount||!sel.isCollapsed)return;
    const prefix=sel.getRangeAt(0).cloneRange();
    const block=sel.anchorNode?.parentElement?.closest("p,div,h1,h2,h3,h4,h5,li");
    if(!block||!editor.contains(block))return;
    prefix.setStart(block,0);
    const mark=prefix.toString();
    if(!/^#{1,5}$/.test(mark)&&mark!=="-")return;
    e.preventDefault();sel.removeAllRanges();sel.addRange(prefix);
    if(mark==="-")document.execCommand("insertUnorderedList");
    else document.execCommand("formatBlock",false,"h"+mark.length);
    document.execCommand("delete");update();
  }
</script>
<svelte:document onselectionchange={remember}/>
<div class="tools" role="group" aria-label={t("documentFormat")}>
  <Dropdown variant="quiet" size="small" {disabled} label={t("paragraphStyleMenu")} selected={level} options={levels}
    displayValue={level==="p"?t("paragraphStyle"):level.toUpperCase()} change={v=>apply("formatBlock",v)}/>
  {#each commands as [cmd,label,mark]}
    <Button variant="plain" size="small" {disabled} label={t(label)} pressed={pressed.includes(cmd)} onmousedown={e=>e.preventDefault()} onclick={()=>apply(cmd)}>
      {#if mark.length===1}<span class={cmd}>{mark}</span>{:else}<Icon name={mark as IconName}/>{/if}
    </Button>
  {/each}
</div>
<div class="body" bind:this={editor} contenteditable={!disabled} role="textbox" tabindex={disabled?-1:0} aria-multiline="true" aria-label={t("markdownBody")}
  data-placeholder={t("composePlaceholder")} oninput={update} onbeforeinput={shortcut}
  onpaste={e=>{e.preventDefault();document.execCommand("insertText",false,e.clipboardData?.getData("text/plain")??"")}}
  ondrop={e=>e.preventDefault()}></div>
<style>
  .tools{display:flex;align-items:center;flex-wrap:wrap;gap:var(--space-xs);border-bottom:var(--size-border) solid var(--color-divider);padding-bottom:var(--space-sm)}
  .tools :global(button[aria-pressed="true"]){background:var(--color-selected);color:var(--color-on-selected)}
  .tools :global(.DesignMenu){inset-inline-start:0;inset-inline-end:auto}
  .bold{font-weight:bold}.italic{font-style:italic}.underline{text-decoration:underline}.strikeThrough{text-decoration:line-through}
  .body{min-height:calc(var(--space-xxxl)*5);padding-block:var(--space-md);white-space:pre-wrap;overflow-wrap:anywhere;font-size:var(--text-callout-size);line-height:var(--text-callout-line)}
  .body:focus{outline:none}.tools:has(+ .body:focus-visible){border-color:var(--color-focus)}
  .body:empty::before{content:attr(data-placeholder);color:var(--color-text-secondary);pointer-events:none}
  .body :global(:is(p,h1,h2,h3,h4,h5,ul)){margin:0 0 var(--space-md)}
  .body :global(h1){font-size:var(--text-display-size)}.body :global(h2){font-size:var(--text-headline-size)}.body :global(h3){font-size:var(--text-title-size)}
</style>
