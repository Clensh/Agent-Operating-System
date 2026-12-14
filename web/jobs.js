import { $, button, icon, update, escape as esc, date, duration, failure } from './ui.js';
import { api } from './client.js';
import { names, comparison, bindComparison } from './checks.js';

let jobs = [];
let selected = null;
let detail = null;
let pending, refreshAgain=false, detailLoad=0;
const active = job => job.ended == null;
const stateIcon = state => state==='passed' ? 'check' : ['queued','running','stopping'].includes(state) ? 'clock' : 'alert';

export function renderJobs(full=false) {
  const list = $('#job-list');
  if (!list) return;
  const items = full ? jobs : jobs.slice(0,4);
  update(list, items.map(job => `
    <button class="data-row job" data-job="${esc(job.id)}" aria-pressed="${selected===job.id && full}">
      <span class="status ${esc(job.state)}">${icon(stateIcon(job.state))}</span>
      <span class="datum"><b>${esc(names[job.task] || 'Unknown check')}</b><small>${esc(job.project)}</small></span>
      <span class="trail"><span class="state ${esc(job.state)}">${esc(job.state)}</span>
      <small>${esc(date(job.created))}</small></span>
    </button>`).join('') || `<div class="blank">${icon('jobs')}<p>No jobs yet</p><a href="#projects">Choose a project to run a check</a></div>`);
}

export async function refreshJobs(){
  if (pending) {refreshAgain=true;return pending;}
  pending=refreshBatch().catch(error=>{
    if ($('#job-list')) update($('#job-list'), '<p class="empty">Job history unavailable. Reconnecting…</p>');
    throw error;
  }).finally(()=>{pending=null;});
  return pending;
}

// If a revision arrives during the fetch, read once more before going idle.
async function refreshBatch() {
  do {
    refreshAgain=false;
    jobs=await api('jobs');
    const activeCount = jobs.filter(active).length;
    $('#queued').textContent = activeCount;
    $('#queued').hidden = !activeCount;
    renderJobs(Boolean($('#job-detail')));
    if ($('#job-detail') && selected && (!detail || active(detail))) await openJob(selected);
  } while (refreshAgain);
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
  const version=++detailLoad;
  if (selected!==id) detail=null;
  selected = id;
  const item = await api('jobs/'+encodeURIComponent(id));
  if (!$('#job-detail') || id!==selected || version!==detailLoad) return;
  detail = item;
  renderJobs(true);
  const node = $('#job-detail');
  update(node, `<div class="section-title"><h2>${esc(names[item.task] || 'Unknown check')}</h2><span class="state ${esc(item.state)}">${esc(item.state)}</span></div>
    <dl><dt>Project</dt><dd>${esc(item.project)}</dd>
      <dt>Submitted</dt><dd>${esc(date(item.created))}</dd>
      <dt>Duration</dt><dd>${item.started ? duration((item.ended || Date.now()/1000)-item.started) : 'Waiting'}</dd>
    </dl>
    ${comparison(item)}
    ${item.output ? `<pre>${esc(item.output)}</pre>` : `<p class="empty">${active(item) ? 'Output appears when this job ends.' : 'No saved output.'}</p>`}
    ${active(item) && item.state!=='stopping' ? button('cancel','Cancel job','close') : ''}`);
  bindComparison(item);
}

export async function cancelJob() {
  if (!selected) return;
  await api('jobs/'+encodeURIComponent(selected)+'/cancel',{});
  detail=null;
  await refreshJobs();
}
