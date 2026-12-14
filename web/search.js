import { $, icon, escape as esc } from './ui.js';

function pathLabel(path,label=path) {
  const kind=/\.(?:md|txt|rst|adoc|log|csv)$/i.test(path)?'document':'source';
  return `<span class="file-path">${icon(kind)}<span>${esc(label)}</span></span>`;
}

export function pathButton(path,label=path) {
  return `<button data-path="${esc(path)}">${pathLabel(path,label)}</button>`;
}

const pageSize=26;
function excerptPage(data) {
  const page=(start,label)=>`<button class="text" data-path="${esc(data.path)}" data-start="${start}" data-hash="${esc(data.sha256)}">${label}</button>`;
  const clipped=new Set(data.truncated_lines);
  const lines=data.lines.map((value,i)=>{
    const line=data.start+i;
    return String(line).padStart(4)+'  '+esc(value)+(clipped.has(line)?' …':'');
  });
  const back=data.start>1?page(Math.max(1,data.start-pageSize),'Previous lines'):'';
  const next=data.next?page(data.next,'Next lines'):'';
  return `<h3>${esc(data.path)}</h3>
    <details class="outline"><summary>File outline</summary><div class="file-list"></div></details><pre>${lines.join('\n')}</pre>
    ${clipped.size ? '<p class="subtle">Long lines are shortened to 400 characters.</p>' : ''}
    <div class="inline">${back}${next}</div>`;
}

function resultButtons(data) {
  return data.results.map(hit=>typeof hit==='string' ? pathButton(hit) :
    `<button data-path="${esc(hit.path)}" data-start="${Math.max(1,hit.line-5)}" data-hash="${esc(data.file_hashes[hit.path])}">${pathLabel(hit.path,hit.path+' · '+hit.line)}<code>${esc(hit.text)}</code></button>`
  ).join('');
}

function bindOutline(menu,call,file) {
  const list=$('.file-list',menu);
  let loaded=false;
  async function load(offset=0) {
    list.setAttribute('aria-busy','true');
    try {
      const {symbols,parser,next}=await call('file_outline',{
        path:file.path,expected_sha256:file.sha256,offset,limit:32
      });
      if (!menu.isConnected) return;
      const entries=symbols.map(s=>
        `<button data-path="${esc(file.path)}" data-hash="${esc(file.sha256)}" data-start="${s.line}">
          ${esc(s.name)}<code>${esc(s.kind)} · line ${s.line}</code>
        </button>`
      ).join('');
      list.innerHTML=entries || '<small>No declarations found in this file.</small>';
      if (parser==='lexical' && entries) list.insertAdjacentHTML('afterbegin','<small>Estimated from source text</small>');
      if (next) {
        const more=document.createElement('button');
        more.textContent='Next declarations';
        more.onclick=()=>load(next);
        list.append(more);
      }
      list.scrollTop=0;
      loaded=true;
    } catch {list.textContent='Outline unavailable. Refresh the file to check for changes.';}
    finally {list.removeAttribute('aria-busy');}
  }
  menu.ontoggle=()=>{
    if (menu.open && !loaded && !list.hasAttribute('aria-busy')) load();
  };
}

export function bindSearch(root, call) {
  const form=$('#search',root), info=$('#search-info',root), hits=$('#hits',root), panel=$('#excerpt',root);
  let page=0, read=0;
  async function search(tool,query,cursor) {
    const version=++page;
    read++;
    panel.removeAttribute('aria-busy');
    info.textContent='Searching…';
    hits.innerHTML=panel.innerHTML='';
    try {
      const data=await call(tool,{query,limit:40,cursor});
      if (page!==version || !root.isConnected) return;
      const count=data.results.length;
      const partial=data.truncated?' · partial results':'';
      info.textContent=`${count} ${count===1?'result':'results'} in ${data.elapsed_ms.toFixed(1)} ms · ${data.skipped} skipped${partial}`;
      hits.innerHTML=resultButtons(data);
      hits.scrollTop=0;
      if (data.next) {
        const next=document.createElement('button');
        next.innerHTML='Next results '+icon('arrow');
        next.onclick=()=>search(tool,query,data.next);
        hits.append(next);
      }
    } catch {
      if (page===version) info.textContent=cursor ? 'Could not continue this search. Search again to refresh the results.' : 'Search failed. Check this workspace and try again.';
    }
  }

  form.onsubmit=event=>{
    event.preventDefault();
    const fields=new FormData(form);
    const query=fields.get('query').trim();
    if (query) search(fields.get('tool'),query);
  };
  form.addEventListener('input',()=>{
    page++;
    read++;
    panel.removeAttribute('aria-busy');
    hits.replaceChildren();
    panel.replaceChildren();
    info.textContent='Search this project for the new query.';
  });

  // Search results and later excerpt pages carry the hash of the same
  // source bytes. Never retry a rejected read without its precondition.
  root.addEventListener('click',async event=>{
    const button=event.target.closest('button[data-path]');
    if (!button) return;
    const {path,start,hash}=button.dataset;
    const version=++read;
    panel.setAttribute('aria-busy','true');
    try {
      const data=await call('read_excerpt',{path,start:Number(start || 1),limit:pageSize,expected_sha256:hash});
      if (read!==version || !root.isConnected) return;
      panel.innerHTML=excerptPage(data);
      bindOutline($('.outline',panel),call,data);
      panel.scrollIntoView({block:'nearest'});
    } catch {
      if (read!==version) return;
      panel.textContent=hash ? 'This version is no longer available. Refresh the search before reading more.' :
        'Cannot read this file. Check its type and size or refresh the project.';
    } finally { if (read===version) panel.removeAttribute('aria-busy'); }
  });
}
