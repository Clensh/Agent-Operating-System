import { $, escape as esc, failure, icon } from './ui.js';
import { pathButton } from './search.js';

// Keep requests local to the selected project. A late reply for an old
// directory must not replace the results of a newer navigation.
export function browse(root, call) {
  const panel=$('#children',root);
  const review=$('#changes',root);
  let page=0;
  async function list(path,cursor) {
    const id=++page;
    panel.setAttribute('aria-busy','true');
    try {
      const data=await call('directory_tree',{path,cursor,limit:30});
      if (page!==id || !panel.isConnected) return;
      const back=path.split('/').slice(0,-1).join('/');
      const entries=data.entries.map(entry=>{
        const label=entry.path.split('/').pop();
        return entry.directory
          ? `<button data-folder="${esc(entry.path)}">${icon('folder')}<span>${esc(label)}</span><small>${entry.files}</small></button>`
          : pathButton(entry.path,label);
      }).join('');
      panel.innerHTML=(path?`<button data-folder="${esc(back)}">← ${esc(path)}</button>`:'')+
        (entries || '<p class="empty">No visible files</p>')+
        (data.next ? `<button data-folder="${esc(path)}" data-cursor="${esc(data.next)}">Next page ${icon('arrow')}</button>`:'')+
        (cursor ? `<button data-folder="${esc(path)}">First page</button>`:'');
      panel.scrollTop=0;
    } catch (error) {
      if (page===id) {panel.textContent='Refresh the project to read this directory.';failure(error);}
    } finally {if (page===id) panel.removeAttribute('aria-busy');}
  }
  root.addEventListener('click',event=>{
    const button=event.target.closest('button[data-folder]');
    if (!button) return;
    $('#browse',root).open=true;
    list(button.dataset.folder,button.dataset.cursor);
  });
  $('#browse',root).ontoggle=event=>{
    if (event.target.open && !page) list('');
  };
  if (!review) return;
  review.ontoggle=async()=>{
    if (!review.open || review.dataset.loaded) return;
    const container=$('.delta',review);
    try {
      const {staged,unstaged}=await call('git_review',{limit:30});
      if (!review.isConnected) return;
      const rows=(label,set)=>set.files.length || set.omitted
        ? `<h3>${label}</h3><ul class="counts">`+
          set.files.map(item=>`<li><span>${esc(item.path)}</span><b>${item.binary?'Binary':'+'+item.added+' −'+item.removed}</b></li>`).join('')+
          (set.omitted?`<li>${set.omitted} omitted</li>`:'')+'</ul>' : '';
      container.innerHTML=rows('Staged',staged)+rows('Unstaged',unstaged);
      review.dataset.loaded='true';
    } catch {container.textContent='Line counts unavailable.';}
  };
}
