import { $, button, icon, update, escape as esc, date, duration, failure } from './ui.js';
import { api } from './client.js';

const names = {map:'Map project', check_diff:'Check diff', verify_git:'Verify Git objects', test_rust:'Run Rust tests'};
let jobs = [];
let selected = null;
let detail = null;
let pending;
const active = job => job.ended == null;
const stateIcon = state => state==='passed' ? 'check' : ['queued','running','stopping'].includes(state) ? 'clock' : 'alert';

export function renderJobs(full=false) {
  const list = $('#job-list');
  if (!list) return;
  const items = full ? jobs : jobs.slice(0,4);
  update(list, items.map(job => `
    <button class="data-row job" data-job="${esc(job.id)}" aria-pressed="${selected===job.id && full}">
      <span class="status ${esc(job.state)}">${icon(stateIcon(job.state))}</span>
      <span class="datum"><b>${esc(names[job.task])}</b><small>${esc(job.project)}</small></span>
      <span class="trail"><span class="state ${esc(job.state)}">${esc(job.state)}</span>
      <small>${esc(date(job.created))}</small></span>
    </button>`).join('') || `<div class="blank">${icon('jobs')}<p>No jobs yet</p><a href="#projects">Choose a project to run a check</a></div>`);
}

export async function refreshJobs(){
  if (pending) return pending;
  pending = api('jobs').then(rows=>{
    jobs = rows;
    const activeCount = jobs.filter(active).length;
    $('#queued').textContent = activeCount;
    $('#queued').hidden = !activeCount;
    renderJobs(Boolean($('#job-detail')));
    if ($('#job-detail') && selected && (!detail || active(detail))) return openJob(selected);
  }).catch(error=>{
    if ($('#job-list')) update($('#job-list'), '<p class="empty">Job history unavailable. Reconnecting…</p>');
    throw error;
  }).finally(()=>{pending=null;});
  return pending;
}

export function jobsPage(){
  selected = detail = null;
  $('#view').innerHTML = `<div class="two-col">
    <section><div class="section-title"><h2>Recent jobs</h2></div><div id="job-list"></div></section>
    <section id="job-detail"><div class="section-title"><h2>Output</h2></div>
      <p class="empty">Select a job to inspect its result.</p></section>
  </div>`;
  renderJobs(true);
}

export async function openJob(id) {
  selected = id;
  const item = await api('jobs/'+encodeURIComponent(id));
  if (!$('#job-detail') || id!==selected) return;
  detail = item;
  renderJobs(true);
  const node = $('#job-detail');
  update(node, `<div class="section-title"><h2>${esc(names[item.task])}</h2><span class="state ${esc(item.state)}">${esc(item.state)}</span></div>
    <dl><dt>Project</dt><dd>${esc(item.project)}</dd>
      <dt>Submitted</dt><dd>${esc(date(item.created))}</dd>
      <dt>Duration</dt><dd>${item.started ? duration((item.ended || Date.now()/1000)-item.started) : 'Waiting'}</dd>
    </dl>
    ${item.output ? `<pre>${esc(item.output)}</pre>` : `<p class="empty">${active(item) ? 'Output appears when this job ends.' : 'No saved output.'}</p>`}
    ${active(item) && item.state!=='stopping' ? button('cancel','Cancel job','close') : ''}`);
}

export async function cancelJob() {
  if (!selected) return;
  await api('jobs/'+encodeURIComponent(selected)+'/cancel',{});
  detail=null;
  await refreshJobs();
}

export async function submit(project, task) {
  if (!project || !Object.hasOwn(names,task)) return;
  const storage = 'aos-pending';
  const pending = JSON.parse(sessionStorage.getItem(storage) || 'null');
  const req = pending?.project === project && pending?.task===task ? pending : {id:crypto.randomUUID(),project,task};
  sessionStorage.setItem(storage, JSON.stringify(req));
  const job = await api('jobs',req);
  sessionStorage.removeItem(storage);
  await refreshJobs().catch(failure);
  return job.id;
}

export function jobForm(){
  return `<form id="submit-job">
    <label for="job-type">Run a check</label>
    <div class="inline"><select id="job-type" name="task">
      ${Object.entries(names).map(([value,label])=>`<option value="${value}">${label}</option>`).join('')}
    </select><button class="primary">${icon('play')}Run</button></div>
    <small id="task-help">Checks run on the server, even after you disconnect.</small>
  </form>`;
}
