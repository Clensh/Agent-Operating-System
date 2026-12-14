import { $, button, icon, update, escape as esc, date, duration, failure } from './ui.js';
import { api } from './client.js';
import { showSteps } from './pipeline.js';
import { names, comparison, bindComparison } from './checks.js';

let jobs = [];
let live = null, serverTime = 0;

export function pipelineProgress(info,at) {
  serverTime=at;
  const timer=$('#job-duration');
  if (timer && detail && active(detail)) timer.textContent=elapsed(detail);
  if (!info && !live) return;
  live=info;
  if (detail && active(detail) && detail.id===info?.id) showSteps($('#ci-progress'),info.steps,elapsed);
}
let selected = null;
let detail = null;
let pending, refreshAgain=false, detailLoad=0;
const active = job => job.ended == null;
const states = {passed:'check',running:'running',queued:'clock',stopping:'stop',cancelled:'stop'};
const label = job => job.label || names[job.task] || 'Unknown check';

function elapsed(job) {
  const ms = job.elapsed_ms;
  if (ms != null) {
    if (ms < 1000) return ms ? ms+' ms' : '<1 ms';
    return ms < 60000 ? (ms / 1000).toFixed(2)+' s' : duration(ms / 1000);
  }
  if (job.started == null) return active(job) ? 'Waiting' : 'Never started';
  if (active(job)) return serverTime>job.started ? duration(serverTime-job.started) : 'Starting…';
  const seconds = job.ended - job.started;
  return seconds < 0 ? 'Unavailable' : seconds ? 'About '+duration(seconds) : 'Under 1 s';
}

export function renderJobs(full=false) {
  const list = $('#job-list');
  if (!list) return;
  const items = full ? jobs : jobs.slice(0,4);
  const focused = list.contains(document.activeElement) && document.activeElement.dataset.job;
  update(list, items.map(job => `
    <button class="data-row job" data-job="${esc(job.id)}">
      <span class="status ${esc(job.state)}">${icon(states[job.state] || 'alert')}</span>
      <span class="datum"><b>${esc(label(job))}</b><small>${esc(job.project)}</small></span>
      <span class="trail"><span class="state ${esc(job.state)}">${esc(job.state)}</span>
      <small>${esc(date(job.created))}</small></span>
    </button>`).join('') || `<div class="blank">${icon('jobs')}<p>No jobs yet</p><a href="#projects">Choose a project to run a check</a></div>`);
  if (full) {
    for (const row of list.querySelectorAll('[data-job]')) {
      row.setAttribute('aria-pressed', row.dataset.job === selected);
      if (row.dataset.job === focused) row.focus({preventScroll:true});
    }
  }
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
  $('#view').innerHTML = `<div class="two-col jobs-space">
    <section class="job-history"><div class="section-title"><h2>Recent jobs</h2></div><div id="job-list"></div></section>
    <section id="job-detail" tabindex="-1" aria-labelledby="job-title">
      <button id="job-back">${icon('arrow')}Back to jobs</button>
      <div id="job-output"><div class="section-title"><h2 id="job-title">Output</h2></div>
      <p class="empty">Select a job to inspect its result.</p></div></section>
  </div>`;
  $('#job-back').onclick = () => {
    const id = selected;
    jobsPage();
    const row = $('#job-list [data-job="'+CSS.escape(id)+'"]') || $('#job-list [data-job]');
    row?.focus({preventScroll:true});
    row?.scrollIntoView({block:'center'});
  };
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
  update($('#job-output'), `<div class="section-title"><h2 id="job-title">${esc(label(item))}</h2><span class="state ${esc(item.state)}">${esc(item.state)}</span></div>
    <dl><dt>Project</dt><dd>${esc(item.project)}</dd>
      <dt>Submitted</dt><dd>${esc(date(item.created))}</dd>
      <dt>Duration</dt><dd id="job-duration">${esc(elapsed(item))}</dd>
    </dl>
    ${comparison(item)}
    ${item.task==='ci'?'<div id="ci-progress" class="pipeline"></div>':''}
    ${item.pipeline && item.output ? `<details id="ci-log"${item.state==='passed'?'':' open'}><summary>View log</summary><pre>${esc(item.output)}</pre></details>` : item.output ? `<pre>${esc(item.output)}</pre>` : `<p class="empty">${active(item) ? 'Output appears when this job ends.' : 'No saved output.'}</p>`}
    ${active(item) && item.state!=='stopping' ? button('cancel','Cancel job','close') : ''}`);
  bindComparison(item);
  if (item.task==='ci') showSteps($('#ci-progress'),item.pipeline || (live?.id===item.id && live.steps),elapsed);
  if (node.dataset.jobId !== id) {
    node.dataset.jobId = id;
    if ($('#job-back').offsetHeight) {
      node.focus({preventScroll:true});
      node.scrollIntoView({block:'start'});
    }
  }
}

export async function cancelJob() {
  if (!detail || detail.id !== selected || !active(detail)) return;
  await api('jobs/'+encodeURIComponent(selected)+'/cancel',{});
  detail=null;
  await refreshJobs();
}
