import { $, icon, escape as esc, failure } from './ui.js';
import { api } from './client.js';
import { submit, jobForm } from './jobs.js';
import { browse } from './tree.js';

let current = '';
let revision = 0;
const tool = (project, name, args={}) => api('tool',{project, tool:name, args});
const changeCount = git => git.staged+git.modified+git.untracked+git.conflicts;
function branch(git) {
  return git.branch || (git.revision ? git.revision.slice(0,8) : 'Unborn branch');
}
const empty = `<p class="empty">Add a Git repository under <code>~/Projects</code> from T3 Code or the desktop.</p>`;
export async function overviewList() {
  const box = $('#project-list');
  const projects = (await api('projects')).slice(0,4);
  if (!box?.isConnected) return;
  box.innerHTML = projects.map((name,i)=>`
    <button class="data-row project" data-project="${esc(name)}">
      <span class="folder">${icon('folder')}</span>
      <span class="datum"><b>${esc(name)}</b><small id="branch-${i}">Reading Git status…</small></span>
      ${icon('arrow')}
    </button>`).join('') || empty;
  for (const [i,name] of projects.entries()) {
    if (!box.isConnected) return;
    const label = $('#branch-'+i,box);
    try {
      const git = await tool(name,'git_state');
      label.innerHTML = `${icon('branch')}${esc(branch(git))} <span>·</span> ${changeCount(git) ? 'Local changes' : 'Clean'}`;
    } catch { label.textContent = 'Git status unavailable'; }
  }
}

function list(entries) {
  return entries.map(([name, count])=>`<li><span>${esc(name)}</span><b>${count}</b></li>`).join('');
}
function details(map,git) {
  const stats = [[git.staged,'staged'],[git.modified,'modified'],[git.untracked,'untracked'],[git.conflicts,'conflicted']].filter(v=>v[0]);
  const changes = stats.length ? stats.map(v=>v.join(' ')).join(' · ') : 'Working tree clean';
  return `<div class="section-title"><h2>Project map</h2><span class="subtle">${map.build_ms.toFixed(1)} ms</span></div>
    <div class="git-state"><b>${icon('branch')}${esc(branch(git))}</b><code>${esc(git.revision?.slice(0,8))}</code></div>
    <p>${esc(changes)}${git.ahead || git.behind ? ` · ${git.ahead} ahead · ${git.behind} behind` : ''}</p>
    ${git.paths.length ? `<details id="changes"><summary>Changed paths</summary><pre>${esc(git.paths.join('\n'))}</pre><div class="delta">Reading line counts…</div></details>` : ''}
    <div class="section-title"><h3>${map.files.toLocaleString()} files</h3><span class="subtle">${map.excluded} excluded</span></div>
    <ul class="counts">${list(map.directories.slice(0,10))}</ul>
    <details id="browse"><summary>Browse files</summary><div id="children" class="file-list"></div></details>
    <details><summary>File types and entry points</summary>
      <ul class="counts">${list(map.extensions)}</ul>
      <div class="file-list">${map.entrypoints.map(pathButton).join('')}</div>
    </details>
    ${jobForm()}`;
}

function pathButton(path) {
  return `<button data-path="${esc(path)}">${esc(path)}</button>`;
}

export async function projectsPage(pick,openJob) {
  const id = ++revision;
  const projects = await api('projects');
  if (id!==revision || !$('#project-select')) return;
  if (!projects.length) {$('#view').innerHTML = empty; return;}
  current = [pick,current].find(name=>projects.includes(name)) || projects[0];
  const select = $('#project-select');
  select.innerHTML = projects.map(name=>`<option>${esc(name)}</option>`).join('');
  select.value = current;
  select.onchange = () => projectsPage(select.value,openJob).catch(failure);
  $('#view').innerHTML = `<div class="two-col project-space">
    <section id="map"><p class="empty">Mapping this workspace…</p></section>
    <section><div class="section-title"><h2>Search project</h2></div>
      <form class="search" id="search">
        <select name="tool" aria-label="Search in"><option value="find_files">Files</option>
          <option value="search_code">Code</option><option value="find_symbols">Symbols</option></select>
        <input name="query" type="search" maxlength="160" placeholder="Search this project" required aria-label="Search this project">
        <button class="primary" aria-label="Search">${icon('search')}</button>
      </form>
      <p class="subtle" id="search-info" role="status">Search filenames, literal code or symbol definitions.</p>
      <div class="file-list" id="hits"></div><div id="excerpt"></div>
    </section>
  </div>`;
  $('#search').onsubmit = event => {
    event.preventDefault();
    search(new FormData(event.currentTarget)).catch(failure);
  };
  const [map,git] = await Promise.all([tool(current,'project_map',{refresh:true}),tool(current,'git_state')]);
  if (id!==revision || !$('#map')) return;
  $('#map').innerHTML = details(map,git);
  const project=current;
  browse($('#map'),(name,args)=>tool(project,name,args));
  $('#submit-job').onsubmit = async event => {
    event.preventDefault();
    const button = $('button',event.currentTarget);
    button.disabled = true;
    try {
      const job = await submit(current,$('#job-type').value);
      if (job) openJob(job);
    } catch(error) {failure(error);}
    finally {button.disabled = false;}
  };
  $('#job-type').onchange = event => {
    $('#task-help').textContent = event.target.value==='test_rust'
      ? 'Cargo runs project code. Use only a repository you trust.'
      : 'Checks run on the server, even after you disconnect.';
  };
  $('#hits').innerHTML = map.entrypoints.slice(0,6).map(pathButton).join('');
}

async function search(fields) {
  const info=$('#search-info'), hits=$('#hits');
  const query = fields.get('query').trim();
  if (!query) return;
  info.textContent = 'Searching…';
  hits.innerHTML = $('#excerpt').innerHTML = '';
  const token=crypto.randomUUID();
  hits.dataset.query=token;
  try {
    const data = await tool(current,fields.get('tool'),{query,limit:40});
    if (hits.dataset.query!==token) return;
    info.textContent = `${data.results.length} results in ${data.elapsed_ms.toFixed(1)} ms · ${data.skipped} skipped${data.truncated?' · partial results':''}`;
    hits.innerHTML = data.results.map(hit=>typeof hit==='string' ? pathButton(hit) :
      `<button data-path="${esc(hit.path)}" data-line="${hit.line}">${esc(hit.path)} · ${hit.line}<code>${esc(hit.text)}</code></button>`).join('');
  } catch (error) { info.textContent = 'Search failed. Check this workspace and try again.'; throw error;}
}

export async function excerpt(path,line=1) {
  const panel=$('#excerpt');
  const data = await tool(current,'read_excerpt',{path,start:Math.max(1,Number(line)-5),limit:26});
  if (!panel?.isConnected) return;
  panel.innerHTML = `<h3>${esc(path)}</h3><pre>${data.lines.map((value,i)=>`${String(data.start+i).padStart(4)}  ${esc(value)}`).join('\n')}</pre>`;
  panel.scrollIntoView({block:'nearest'});
}
