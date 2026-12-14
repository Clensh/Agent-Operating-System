import { $, bytes, escape as esc, button, icon, date, duration, update } from './ui.js';
import { api } from './client.js';

const row = (key,value) => `<dt>${esc(key)}</dt><dd>${esc(value)}</dd>`;

export function systemPage(data) {
  $('#view').innerHTML = `<div class="two-col">
    <section>
      <div class="section-title"><h2>Machine</h2></div>
      <dl id="specs"></dl>
      <div class="section-title"><h2>Software updates</h2></div>
      <div id="updates"></div>
    </section>
    <section>
      <div class="section-title"><h2>Connections</h2>${button('providers','Check sign-in','refresh','text')}</div>
      <div id="provider-list"></div>
      <p class="subtle">Use a terminal on the private desktop or in T3 Code to sign in. Run only the commands for the tools you use.</p>
      <div class="section-title"><h2>Agent tools</h2></div>
      <p class="subtle">Run <code>aos</code> in a Git working tree. Codex and Claude can use these tools through the Agent OS MCP server.</p>
      <pre>aos map
aos find router
aos grep handle_request
aos git</pre>
    </section>
  </div>`;
  providerRows(data);
  systemStatus(data);
}

function providerRows(data,auth={}) {
  const row = (name,label,command) => {
    const status = auth[name]===true?'Signed in':auth[name]===false?'Signed out':Object.hasOwn(auth,name)?'Unknown':'Not checked';
    return `<div class="connection"><div><b>${esc(label)}</b> <span>${esc(data.versions[name])}</span>
      <code>${command}</code></div><span class="${auth[name]?'passed':''}">${status}</span></div>`;
  };
  update($('#provider-list'),row('codex','Codex','codex login --device-auth')+row('claude','Claude Code','claude auth login')+row('github','GitHub','gh auth login --web'));
}

export async function checkProviders(data) {
  const result = await api('providers');
  if ($('#provider-list')) providerRows(data,result);
}

export function systemStatus(data) {
  const m=data.metrics, u=data.update;
  update($('#specs'), row('System','Agent OS '+data.version)+row('Deployment',data.machine?.mode || 'Workstation')+
    row('CPU',m.cores+' vCPU')+row('RAM',bytes(m.mem_total))+row('Workspace free',bytes(m.disk_free))+
    row('Host disk free',bytes(m.host_free))+row('Uptime',duration(m.uptime))+
    row('T3 Code',data.t3?'Running · '+data.versions.t3:'Unavailable')+row('Job worker',data.worker?'Running':'Unavailable'));
  update($('#updates'),u ? `<dl>${row('Channel',u.channel)}${row('Last check',u.checked ? date(u.checked):'Waiting for first check')}
    ${row('Status',u.status)}${u.pending?row('Pending release',u.pending):''}</dl>
    <p class="subtle">${esc(u.detail)}</p>` : '<p class="empty">Waiting for the update service to report its status.</p>');
}

export function desktopPage(data) {
  const running = data.desktop==='running', starting = data.desktop==='starting';
  const status = {running:'Desktop running',off:'Desktop is off',starting:'Starting desktop…',failed:'Desktop failed to start'};
  update($('#view'),`<section class="desktop-intro">
    <div class="screen">${icon('desktop')}</div><h2>${status[data.desktop] || 'Status unknown'}</h2>
    <p>${running?'Reconnect to your existing session. Closing the browser tab keeps your applications open.':'Start a private Xfce session for a terminal, file manager and graphical apps. It uses no desktop resources while off.'}</p>
    <div class="actions">
      ${starting ? '<button disabled>Starting…</button>' : button('desktop',running?'Open desktop':'Start desktop',running?'up-right':'power','primary')}
      ${running || starting ? button('stop','End session','close') : ''}
    </div></section>`);
}
