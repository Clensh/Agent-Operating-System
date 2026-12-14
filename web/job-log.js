import { $, icon } from './ui.js';
import { api } from './client.js';

// No output belongs in the shared event stream. Fetch only the selected
// job's changed tail. Detaching a view invalidates any late responses.
const views = new WeakMap();
const terminal = /\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))|[\x00-\x08\x0b-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g;
const clean = raw => raw.replace(/\r\n?/g,'\n').replace(terminal,'').trim();

export function logPanel() {
  return `<section id="ci-log" aria-labelledby="ci-log-title">
    <div><h3 id="ci-log-title">Live output</h3>
      <button class="text" aria-controls="ci-log-text" aria-expanded="false" hidden></button></div>
    <pre id="ci-log-text" tabindex="0" aria-label="Job output" hidden></pre>
    <p class="subtle">Waiting for output…</p>
  </section>`;
}

function excerpt(output, live, failed) {
  if (live) return output.split('\n').slice(-4).join('\n').slice(-420);
  // The saved summary already shows steps above. Prioritize a failing
  // command's diagnostics, even if a different command printed more text.
  const chunks=output.split(/\n(?=\[[\w.-]{1,48}\] )/);
  const failure=failed && chunks.find(chunk=>chunk.startsWith(`[${failed}] `));
  const body=failure || (chunks.length>1 ? chunks[1] : output);
  return body.trim().split('\n').slice(0,5).join('\n').slice(0,520);
}

function show(panel, state, raw, live, failed) {
  const full=clean(raw);
  const brief=excerpt(full,live,failed);
  const pre=$('pre',panel), toggle=$('button',panel);
  $('#ci-log-title',panel).textContent=live?'Live output':failed?'Failure output':'Output';
  $('p',panel).hidden=Boolean(full);
  $('p',panel).textContent=live?'Waiting for output…':'No saved output.';
  pre.hidden=!full;
  toggle.hidden=brief===full;
  function paint() {
    const follow=pre.scrollHeight-pre.scrollTop<=pre.clientHeight+6;
    const value=state.expanded?full:brief;
    if (pre.textContent!==value) pre.textContent=value;
    toggle.setAttribute('aria-expanded',String(state.expanded));
    toggle.innerHTML=state.expanded?'Collapse':icon('expand')+(live?'Expand':'View log');
    if (live && (follow || !state.expanded)) pre.scrollTop=pre.scrollHeight;
  }
  toggle.onclick=()=>{state.expanded=!state.expanded;paint();};
  paint();
}

export async function showLog(item, snapshot) {
  const panel=$('#ci-log');
  if (!panel) return;
  let state=views.get(panel);
  if (!state || state.id!==item.id) {
    state={id:item.id,revision:0,expanded:false};
    views.set(panel,state);
  }
  if (item.ended!=null) {
    const failed=item.pipeline?.find(s=>s.state==='failed')?.id;
    show(panel,state,item.output||'',false,failed);
    return;
  }
  if (document.hidden || !snapshot?.log_revision || snapshot.id!==item.id ||
      state.busy || state.revision>=snapshot.log_revision) return;
  state.busy=true;
  try {
    const data=await api('jobs/'+encodeURIComponent(item.id)+'/log');
    if (!panel.isConnected || views.get(panel)!==state || data?.id!==item.id ||
        typeof data.text!=='string' || data.revision<=state.revision) return;
    state.revision=data.revision;
    show(panel,state,data.text,true);
  } catch {
    // Retry on a new sample. Keep the last good output visible.
    if (panel.isConnected && views.get(panel)===state && !state.revision)
      $('p',panel).textContent='Output unavailable. Retrying…';
  } finally { state.busy=false; }
}
