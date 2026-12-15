import { $, bytes, escape as esc, button, icon, date, duration, update } from './ui.js';
import { api } from './client.js';

const row = (key,value) => `<dt>${esc(key)}</dt><dd>${esc(value)}</dd>`;

export function systemPage(data) {
  $('#view').innerHTML = `<div class="two-col system-space">
    <section>
      <div class="section-title"><h2>${icon('server')}Machine</h2></div>
      <dl id="specs"></dl>
      <div class="section-title"><h2>${icon('shield')}Updates</h2>${button('update','Check now','refresh','text')}</div>
      <div id="updates" role="status"></div>
      <details id="component-info" hidden><summary>Release and tool versions</summary><dl></dl></details>
      <details id="package-info" hidden><summary>Ubuntu development packages</summary><dl></dl></details>
      <section id="workloads" hidden>
        <div class="section-title"><h2>${icon('pulse')}Workloads</h2></div>
        <table aria-label="Agent service usage">
          <thead><tr><th>Service</th><th>CPU</th><th>RAM</th><th>Tasks</th></tr></thead>
          <tbody></tbody>
        </table>
        <p class="subtle">CPU is a share of all cores. RAM excludes file cache. Tasks include threads.</p>
      </section>
    </section>
    <section>
      <div class="section-title"><h2>${icon('link')}Connections</h2>${button('providers','Check sign-in','refresh','text')}</div>
      <div id="provider-list"></div>
      <p class="subtle">${data.roles?.agents===false?'Use the private Mac connection for GitHub.':'Sign in from a terminal on the desktop or in T3 Code.'}</p>
      <div class="section-title"><h2>${icon('terminal')}Agent tools</h2></div>
      <div id="inventory" aria-live="polite"><p>Checking installed tools…</p></div>
      <p class="subtle">Run <code>aos guide</code> in T3 Code for examples and <code>aos capabilities</code> in a repository for project checks.</p>
    </section>
  </div>`;
  providerRows(data);
  inventory($('#inventory'));
  const packages=$('#package-info');
  packages.ontoggle=()=>{ if (packages.open) packageVersions(packages); };
}

async function packageVersions(panel) {
  const list=$('dl',panel);
  list.textContent='Checking package versions…';
  try {
    const data=(await api('capabilities')).updates?.packages;
    if (!data) throw new Error();
    const names=Object.keys({...data.versions,...data.changes}).sort();
    list.innerHTML=names.map(name=>{
      const current=data.versions[name] || 'New';
      const change=data.changes[name];
      return row(name,change ? current+' → '+change : data.held.includes(name) ? current+' · On hold' : current);
    }).join('');
  } catch { list.textContent='Package versions unavailable. Close and reopen to retry.'; }
}

async function inventory(node) {
  try {
    const {commands,checks,read_tools:tools} = await api('capabilities');
    if (!node.isConnected) return;
    const groups = Object.entries(commands);
    const count = groups.reduce((sum,[,items])=>sum+items.length,0);
    const metric = (n,title)=>`<small><strong>${n}</strong>${title}</small>`;
    const list = (title, items)=>`<details><summary>${esc(title)}</summary><code>${esc(items.join(' '))}</code></details>`;
    const available=checks.filter(check=>check.installed).map(check=>check.runner);
    const missing=checks.filter(check=>!check.installed).map(check=>check.requires);
    node.innerHTML = `<div class="catalog">
      ${metric(count,'Commands')}${metric(available.length,'Test runners')}${metric(tools.length,'MCP tools')}
    </div>`+list('Codex and Claude tools',tools)+list('Test runners',available)+
      (missing.length ? list('Missing runtimes',missing) : '')+
      groups.filter(([,items])=>items.length).map(([name,items])=>list(name[0].toUpperCase()+name.slice(1),items)).join('');
  } catch { node.textContent='Cannot read installed commands. Reopen System to retry.'; }
}

function providerRows(data,auth={}) {
  const row = (name,label,command) => {
    const status = auth[name]===true?'Signed in':auth[name]===false?'Signed out':Object.hasOwn(auth,name)?'Unknown':'Not checked';
    return `<div class="connection ${name}">${icon(name)}<div><b>${esc(label)}</b> <span>${esc(data.versions[name])}</span>
      <code>${command}</code></div><span class="${auth[name]?'passed':''}">${status}</span></div>`;
  };
  const agents=data.roles?.agents!==false;
  update($('#provider-list'),(agents?row('codex','Codex','codex login --device-auth')+row('claude','Claude Code','claude auth login'):'')+
    row('github','GitHub',agents?'aos github login':'agent-os github login'));
}

export async function checkProviders(data) {
  const result = await api('providers');
  if ($('#provider-list')) providerRows(data,result);
}

export async function requestCheck() {
  const box=$('#updates');
  await api('update',{});
  if (box?.isConnected) update(box,'<p class="subtle">Update check requested. Repeated checks are grouped for two minutes.</p>');
}

function releaseInfo(u) {
  const panel=$('#component-info');
  panel.hidden=!u?.components;
  if (panel.hidden) return;
  const labels={t3:'T3 Code',codex:'Codex',claude:'Claude Code',gh:'GitHub CLI',tsc:'TypeScript',node:'Node.js',novnc:'noVNC'};
  const versions=Object.entries({...u.components,...u.changes}).map(([name])=>{
    const current=u.components[name] || 'New';
    const candidate=u.changes?.[name];
    return row(labels[name] || name,candidate ? current+' → '+candidate : current);
  });
  update($('dl',panel),row('Sequence',u.sequence)+row('Source commit',u.commit?.slice(0,12))+versions.join(''));
}

const serviceNames={t3:'T3 Code',worker:'Worker',desktop:'Desktop',console:'Console'};
function workloads(services) {
  const block=$('#workloads');
  block.hidden=!services?.length;
  if (block.hidden) return;
  const rows=services.map(item=>{
    const cpu=Number.isFinite(item.cpu_percent)?item.cpu_percent.toFixed(1)+'%':'—';
    const name=serviceNames[item.service] || item.service;
    const warning=item.oom_kills?`<small class="failed">${esc(item.oom_kills)} killed for low memory</small>`:'';
    return `<tr><th scope="row">${esc(name)}${warning}</th><td>${cpu}</td><td>${bytes(item.anonymous_bytes)}</td><td>${esc(item.tasks)}</td></tr>`;
  });
  update($('tbody',block),rows.join(''));
}

export function systemStatus(data) {
  const m=data.metrics, u=data.update;
  const mode={agents:'Agents only',ci:'CI only',both:'Agents + CI'}[data.roles?.mode || 'both'] || 'Unknown';
  update($('#specs'), row('System','Agent OS '+data.version)+row('Deployment',data.machine?.mode || 'Workstation')+
    row('Operating mode',mode)+
    row('CPU',m.cores+' vCPU')+row('RAM',bytes(m.mem_total))+row('Workspace free',bytes(m.disk_free))+
    row('Host disk free',bytes(m.host_free))+row('Uptime',duration(m.uptime))+
    (Number.isFinite(m.build_memory)?row('Build headroom',bytes(m.build_memory)):'')+
    (Number.isInteger(data.buildSlots)?row('Build slots',data.buildSlots):'')+
    row('T3 Code',data.roles?.agents===false?'Disabled':data.t3?'Running · '+data.versions.t3:'Unavailable')+row('Job worker',data.roles?.ci===false?'Disabled':data.worker?'Running':'Unavailable'));
  const activating=u?.status==='Activating';
  const checking=activating || ['Checking','Preparing','Updating tools'].includes(u?.status);
  const control=$('[data-action="update"]');
  control.disabled=Boolean(data.drain || control.dataset.busy || checking || u?.requested);
  const queued=u?.requested && !activating;
  const summary=queued ? 'Check queued' : u?.status;
  const note=queued ? 'Repeated checks are grouped for two minutes.' : u?.detail;
  const profile=u?.development;
  const packages=$('#package-info');
  packages.hidden=!profile;
  const revision=profile && [profile.checked,profile.pending,profile.installed,u.sequence].join('/');
  if (profile && packages.dataset.revision!==revision) {
    packages.dataset.revision=revision;
    if (packages.open) packageVersions(packages);
  }
  const tools=profile ? row('Dev packages',profile.installed+' installed · '+profile.status)+
    (profile.pending ? row('Package updates',profile.pending+' ready'):'')+
    (profile.held ? row('On hold',profile.held):'')+
    (profile.checked ? row('Package check',date(profile.checked)):'') : '';
  update($('#updates'),u ? `<dl>${row('Channel',u.channel)}${row('Last verified',u.checked ? date(u.checked):'Waiting for first check')}
    ${row('Status',summary)}${u.pending?row('Pending release',u.pending):''}
    ${u.pending && !activating?row('Apply',u.reboot?'Reboot when idle':u.activation==='live'?'Live':'When idle'):''}${tools}</dl>
    <p class="subtle">${esc(note)}</p>` : '<p class="empty">Waiting for the update service to report its status.</p>');
  releaseInfo(u);
  workloads(data.services);
}

const dock=['projects','terminal','t3','browser','editor'].map(app=>
  `<img src="dock/${app}.svg" alt="" width="36" height="36">`
).join('');

export function desktopPage(data) {
  const running = data.desktop==='running', starting = data.desktop==='starting';
  const status = {running:'Desktop running',off:'Desktop is off',starting:'Starting desktop…',failed:'Desktop failed to start'};
  update($('#view'),`<section class="desktop-intro">
    <div class="screen" aria-hidden="true"><div>${dock}</div></div><h2>${status[data.desktop] || 'Status unknown'}</h2>
    <p>${running?'Reconnect to your existing session. Closing the browser tab keeps your applications open.':'Start Xfce to open Projects, Terminal, T3 Code, Firefox and the editor. The desktop only runs when you start it.'}</p>
    <div class="actions">
      ${starting ? '<button disabled>Starting…</button>' : button('desktop',running?'Open desktop':'Start desktop',running?'up-right':'power','primary')}
      ${running || starting ? button('stop','End session','close') : ''}
    </div></section>`);
}
