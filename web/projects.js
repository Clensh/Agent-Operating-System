import { $, icon, escape as esc, failure } from './ui.js';
import { api } from './client.js';
import { bindCheck, jobForm } from './checks.js';
import { browse } from './tree.js';
import { bindSearch, pathButton } from './search.js';

let current = '';
let revision = 0;
const tool = (project, name, args={}) => api('tool',{project, tool:name, args});
const changeCount = git => git.staged+git.modified+git.untracked+git.conflicts;
function branch(git) {
  return git.branch || (git.revision ? git.revision.slice(0,8) : 'Unborn branch');
}
const empty = `<p class="empty">From your Mac, run <code>agent-os github clone OWNER/REPO</code> to add a GitHub project under <code>~/Projects</code>.</p>`;
export async function overviewList() {
  const box = $('#project-list');
  const projects = (await api('projects')).slice(0,4);
  if (!box?.isConnected) return;
  box.innerHTML = projects.map((name,i)=>`
    <button class="data-row project" data-project="${esc(name)}">
      <img src="dock/projects.svg" width="37" height="37" alt="">
      <span class="datum"><b>${esc(name)}</b><small id="branch-${i}">Reading Git status…</small></span>
      ${icon('arrow')}
    </button>`).join('') || empty;
  // Match the server's two workspace permits. A slot can take the next
  // project as soon as its current Git call finishes.
  const queue = projects.entries();
  async function loadBranches() {
    for (const [i,name] of queue) {
      if (!box.isConnected) return;
      const label = $('#branch-'+i,box);
      try {
        const git = await tool(name,'git_state');
        if (!label.isConnected) return;
        label.innerHTML = `${icon('branch')}${esc(branch(git))} <span>·</span> ${changeCount(git) ? 'Local changes' : 'Clean'}`;
      } catch {
        if (label.isConnected) label.textContent = 'Git status unavailable';
      }
    }
  }
  await Promise.all([loadBranches(),loadBranches()]);
}

function list(entries) {
  return entries.map(([name, count])=>`<li><span>${esc(name)}</span><b>${count}</b></li>`).join('');
}
function versionControl(git) {
  if (!git) return '<p class="empty">Git status unavailable. Refresh to try again.</p>';
  const stats = [[git.staged,'staged'],[git.modified,'modified'],[git.untracked,'untracked'],[git.conflicts,'conflicted']].filter(v=>v[0]);
  const changes = stats.length ? stats.map(v=>v.join(' ')).join(' · ') : 'Working tree clean';
  return `<div class="git-state"><b>${icon('branch')}${esc(branch(git))}</b><code>${esc(git.revision?.slice(0,8))}</code></div>
    <p>${esc(changes)}${git.submodules ? ' · Includes submodule changes' : ''}${git.ahead || git.behind ? ` · ${git.ahead} ahead · ${git.behind} behind` : ''}</p>
    ${git.paths.length ? `<details id="changes"><summary>Changed paths</summary><pre>${esc(git.paths.join('\n'))}</pre><div class="delta">Reading line counts…</div></details>` : ''}
    `;
}

function details(map,git,capabilities) {
  const form=capabilities?.roles?.ci===false
    ? '<p class="subtle">The check queue is disabled in this operating mode.</p>'
    : jobForm(capabilities?.checks || [],capabilities?.ci?.configured);
  const title=`<div class="section-title"><h2>${icon('map')}Project map</h2>`;
  if (!map) return title+'</div>'+versionControl(git)+'<p class="empty">File inventory unavailable.</p>'+form;
  return `${title}<span class="subtle">${map.build_ms.toFixed(1)} ms</span></div>
    ${versionControl(git)}
    <div class="section-title"><h3>${map.files.toLocaleString()} files</h3><span class="subtle">${map.excluded} excluded</span></div>
    <ul class="counts">${list(map.directories.slice(0,10))}</ul>
    <details id="browse"><summary>Browse files</summary><div id="children" class="file-list"></div></details>
    <details><summary>File types and entry points</summary>
      <ul class="counts">${list(map.extensions)}</ul>
      <div class="file-list">${map.entrypoints.map(path=>pathButton(path)).join('')}</div>
    </details>
    ${form}`;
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
    <section><div class="section-title"><h2>${icon('search')}Search project</h2></div>
      <form class="search" id="search">
        <select name="tool" aria-label="Search in"><option value="find_files">Files</option>
          <option value="search_code">Code</option><option value="find_symbols">Symbols</option><option value="find_references">Refs</option></select>
        <input name="query" type="search" maxlength="160" placeholder="Search this project" required aria-label="Search this project">
        <button class="primary" aria-label="Search">${icon('search')}</button>
      </form>
      <p class="subtle" id="search-info" role="status">Search filenames, literal code, definitions or references.</p>
      <div class="file-list" id="hits"></div><div id="excerpt" aria-live="polite"></div>
    </section>
  </div>`;
  const project=current;
  const call=(name,args)=>tool(project,name,args);
  const root=$('.project-space');
  bindSearch(root,call);
  const calls=['project_map','git_state','workspace_capabilities'].map(tool=>({tool}));
  const {results}=await call('batch',{calls,refresh:true}).catch(error=>{
    if (root.isConnected) $('#map',root).textContent='Could not inspect this project. Refresh to try again.';
    throw error;
  });
  if (id!==revision || !root.isConnected) return;
  const [map,git,capabilities]=results.map(r=>r.result);
  $('#map',root).innerHTML = details(map,git,capabilities);
  if (map) browse($('#map',root),call);
  if (!capabilities) failure(new Error('Language checks are unavailable. Refresh to try again.'));
  if (capabilities?.roles?.ci!==false) bindCheck(project,openJob,call);
  if (map && !$('#search input').value) $('#hits').innerHTML = map.entrypoints.slice(0,6).map(path=>pathButton(path)).join('');
}
