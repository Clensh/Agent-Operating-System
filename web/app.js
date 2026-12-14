import { $, icon, button, duration, stamp, failure, update, text, invalidate } from './ui.js';
import { connect, api, events, popup, launchT3 } from './client.js';
import { trace, traceControls, record, readings, seed } from './trace.js';
import { projectsPage, overviewList } from './projects.js';
import { jobsPage, renderJobs, refreshJobs, openJob, cancelJob, pipelineProgress } from './jobs.js';
import { systemPage, systemStatus, desktopPage, checkProviders, requestCheck } from './system.js';
import { signIn } from './sign-in.js';

const pages = {
  overview:['Overview',''],
  projects:['Projects','Inspect a working tree, find code and run checks.'],
  jobs:['Jobs','Follow queued work and review the last 40 jobs.'],
  desktop:['Desktop','Your private graphical session on this machine.'],
  system:['System','Machine settings, updates and provider access.']
};
let section = '';
let data, pick, target;
let connected = false;
let lastJobs = null;

function showJob(id) {
  if (section==='jobs') return openJob(id).catch(failure);
  target = id;
  location.hash = 'jobs';
}

function overview() {
  $('#view').innerHTML = trace+`
    <div class="two-col ledger">
      <section>
        <div class="section-title"><h2>Projects</h2><a href="#projects">View all ${icon('arrow')}</a></div>
        <div id="project-list"><p class="empty">Reading working trees…</p></div>
      </section>
      <section>
        <div class="section-title"><h2>Recent jobs</h2><a href="#jobs">View all ${icon('arrow')}</a></div>
        <div id="job-list"><p class="empty">Loading jobs…</p></div>
      </section>
    </div>`;
  traceControls();
  renderJobs();
  loadProjects();
}

function loadProjects() {
  const box = $('#project-list');
  if (!connected) {
    box.textContent='Waiting for the server to reconnect…';
    return;
  }
  overviewList().catch(error => {
    if (!box.isConnected) return;
    box.textContent='Could not inspect projects. Refresh to try again.';
    failure(error);
  });
}

function syncSample(sample) {
  const reconnected = !connected;
  connected = true;
  const modeChanged=data && data.roles?.mode !== sample.roles?.mode;
  data=sample;
  const agents=data.roles?.agents!==false, ci=data.roles?.ci!==false;
  $('a[href="#desktop"]').hidden=!agents;
  $('.rail-link[data-action="pair"]').hidden=!agents;
  if (reconnected) {
    text('#connection','Live');
    $('#connection').className='live';
  }
  text('#sample',stamp(data.at));
  text('#machine',data.machine?.name || 'Workstation');
  text('#region',data.machine?.region || '');
  text('#version','Agent OS '+data.version);
  const notice=(!ci && !agents)?'Operating mode unavailable. New work is paused.':data.drain?'Maintenance pending. New work is paused.':ci && data.restriction?data.restriction+'. Heavy checks will wait.':
    ci && !data.worker?'Job worker unavailable. Queued work will wait.':agents && !data.t3?'T3 Code is unavailable. Reconnecting…':'';
  const banner=$('#notice');
  if (banner.hidden!==!notice) banner.hidden=!notice;
  text('#notice',notice);
  record(data);
  pipelineProgress(data.pipeline,data.at);
  if (!section || modeChanged) navigate(false);
  else {
    if (reconnected && section==='overview') loadProjects();
    showSample();
  }
  if (reconnected) api('history').then(seed).catch(failure);
  if (reconnected || data.jobRevision !== lastJobs) {
    lastJobs=data.jobRevision;
    refreshJobs().catch(error=>{ lastJobs = null; failure(error); });
  }
}

function launchControls() {
  for (const node of document.querySelectorAll('[data-action="pair"],[data-action="desktop"]')) {
    const unavailable = node.dataset.action==='pair' ? !data?.t3 : data?.desktop==='starting';
    node.disabled=!connected || data?.drain || unavailable || node.dataset.busy==='true';
  }
}

// Navigation can repaint the last sample without marking a lost connection live.
function showSample() {
  if (section==='overview') {
    readings(data.metrics);
    const active=data.activity?.active;
    const threads=data.roles?.mode==='ci'?'CI only':active==null?'Agent activity unknown':active===0?'No active agents':active+' active agent'+(active===1?'':'s');
    text('#subtitle',threads+' · Up '+duration(data.metrics.uptime));
    const desk=$('[data-action="desktop"]',$('#actions'));
    if (desk) update(desk, icon('desktop')+(data.desktop==='off'?'Start desktop':data.desktop==='running'?'Open desktop':data.desktop==='failed'?'Retry desktop':'Starting…'));
  }
  if (section==='desktop') desktopPage(data);
  if (section==='system') systemStatus(data);
  launchControls();
}

function navigate(refresh=true) {
  if (!data) return;
  const key=location.hash.slice(1);
  section=Object.hasOwn(pages,key) && (key!=='desktop' || data.roles?.agents!==false)?key:'overview';
  const [title,subtitle]=pages[section];
  document.title=title+' · Agent OS';
  invalidate($('#view'));
  $('#view').setAttribute('aria-busy','false');
  $('#page-title').textContent=title;
  text('#subtitle',subtitle);
  for (const link of document.querySelectorAll('nav a')) {
    if (link.hash==='#'+section) link.setAttribute('aria-current','page');
    else link.removeAttribute('aria-current');
  }
  $('#actions').innerHTML='';
  if (section==='overview') {
    $('#actions').innerHTML=data.roles?.agents===false
      ? '<a class="text" href="#projects">Open projects '+icon('arrow')+'</a>'
      : button('desktop','Start desktop','desktop')+
      `<button class="primary" data-action="pair">Open T3 Code ${icon('up-right')}</button>`;
    overview();
    if (refresh && connected) refreshJobs().catch(failure);
  }
  if (section==='projects') {
    $('#actions').innerHTML='<select id="project-select" aria-label="Project"></select>'+button('reload','Refresh','refresh');
    $('#view').innerHTML='';
    projectsPage(pick,showJob).catch(failure);
    pick=null;
  }
  if (section==='jobs') {
    $('#actions').innerHTML=button('reload','Refresh','refresh');
    jobsPage();
    if (target) {openJob(target).catch(failure); target = null;}
    if (refresh && connected) refreshJobs().catch(failure);
  }
  if (section==='system') systemPage(data);
  showSample();
  window.scrollTo({top:0});
}

async function action(name) {
  if (name==='reload') return navigate();
  if (name==='providers') return checkProviders(data);
  if (name==='update') return requestCheck();
  if (name==='cancel') return cancelJob();
  if (name==='stop') {$('#confirm-stop').showModal(); return;}
  if (name==='desktop' || name==='pair') {
    const win=popup();
    try {
      let url;
      if (name==='desktop') {
        url='/desktop.html';
      } else {
        url=(await api('t3',{})).url;
      }
      if (win) win.location.replace(url);
      else location.assign(url);
    } catch (error) {win?.close();throw error;}
  }
}

$('#confirm-stop').onclose = async event => {
  if (event.target.returnValue==='stop') {
    event.target.returnValue='cancel';
    try {await api('desktop',{action:'stop',confirmed:true});} catch (error) {failure(error);}
  }
};

document.addEventListener('click',async event=>{
  const el=event.target.closest('button');
  if (!el || el.disabled) return;
  const d=el.dataset;
  if (d.job) return showJob(d.job);
  if (d.project) {pick=d.project;location.hash='projects';return;}
  if (!d.action) return;
  el.disabled=true;
  d.busy='true';
  try {await action(d.action);}
  catch(error) {failure(error);}
  finally {el.disabled=false;delete d.busy;launchControls();}
});

function offline(message) {
  connected=false;
  launchControls();
  if (message) {
    signIn(message);
    return;
  }
  $('#connection').textContent=message?'Disconnected':'Reconnecting';
  $('#connection').className='offline';
  $('#notice').hidden=false;
  text('#notice',message || (data?'Showing the last sample from '+stamp(data.at)+'. Reconnecting…':'Waiting for the server…'));
  if (!data) {
    text('#subtitle','Private workspace');
    $('#view').setAttribute('aria-busy','false');
  }
}

window.onhashchange=()=>navigate();
connect().then(async()=>{
  if (launchT3) {
    try { location.replace((await api('t3',{})).url); return; }
    catch (error) { failure(error); }
  }
  return events(syncSample,offline);
}).catch(error=>signIn(error.message));
