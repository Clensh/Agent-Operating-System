import { $, icon, escape as esc, failure } from './ui.js';
import { api } from './client.js';
import { preview } from './pipeline.js';

export const names = {
  ci:'CI pipeline',map:'Map project', check_diff:'Check diff', verify_git:'Verify Git objects'
};
const help = 'Checks run on the server, even after you disconnect.';
const fingerprint = project => api('tool',{project, tool:'git_fingerprint', args:{}});

function group(title, checks) {
  if (!checks.length) return '';
  const options = checks.map(c =>
    `<option value="${esc(c.task)}"${c.installed?'':' disabled'}>${esc(c.label)}${c.installed?'':' · needs '+esc(c.requires)}</option>`
  ).join('');
  return `<optgroup label="${title}">${options}</optgroup>`;
}

export function jobForm(checks,configured){
  return `<form id="submit-job">
    <label for="job-type">Run a check</label>
    <div class="inline"><select id="job-type" name="task" aria-describedby="task-help">
      ${Object.entries(names).filter(([id])=>id!=="ci" || configured).map(([value,label])=>`<option value="${value}">${label}</option>`).join('')}
      ${group('Detected in this project', checks.filter(c=>c.installed && c.detected))}
      ${group('Other checks', checks.filter(c=>c.installed && !c.detected))}
      ${group('Not installed', checks.filter(c=>!c.installed))}
    </select><button class="primary">${icon('play')}Run</button></div>
    <label id="guard" hidden><input type="checkbox" name="guard"> Require unchanged Git inputs</label>
    <small id="task-help">${help}</small>
    ${configured?'<details id="ci-plan"><summary>Preview pipeline</summary><div class="ci-body"></div></details>':''}
  </form>`;
}

async function submit(project, task, guarded) {
  const storage='aos-pending';
  const previous=JSON.parse(sessionStorage.getItem(storage) || 'null');
  const retry=previous?.project===project && previous.task===task && Boolean(previous.expected_sha256)===guarded;
  const req=retry ? previous : {id:crypto.randomUUID(),project,task};
  if (guarded && !retry) {
    req.expected_sha256=(await fingerprint(project)).sha256;
    if (!req.expected_sha256) throw new Error('Some Git inputs cannot be compared. Review the working tree before running this check.');
  }
  sessionStorage.setItem(storage, JSON.stringify(req));
  const result=await api('jobs',req);
  if (JSON.parse(sessionStorage.getItem(storage) || 'null')?.id===req.id) sessionStorage.removeItem(storage);
  return result.id;
}

export function bindCheck(project, openJob, call) {
  const form=$('#submit-job');
  const select=$('#job-type',form);
  const guard=$('#guard',form);
  const box=$('input',guard);
  const plan=$('#ci-plan',form);
  preview(form,call);
  select.onchange=()=>{
    const ci=select.value==='ci';
    const runner=ci || select.value.startsWith('test_');
    if (plan) plan.hidden=!ci;
    box.disabled=ci;
    guard.hidden=!runner || ci;
    $('#task-help',form).textContent=ci ? 'Review .aos/ci.json first. The worker checks that Git inputs stay unchanged.' : runner ? 'This runs project code. Use only a repository you trust.' : help;
  };
  select.onchange();
  form.onsubmit=async event=>{
    event.preventDefault();
    const button=$('button',form);
    if (button.disabled) return;
    button.disabled=select.disabled=box.disabled=true;
    try {
      const job=await submit(project,select.value,select.value==='ci' || (!guard.hidden && box.checked));
      if (form.isConnected) openJob(job);
    } catch(error) { failure(error); }
    finally {button.disabled=select.disabled=false;select.onchange();}
  };
}

export function comparison(job) {
  if (!job.verified_sha256) return '';
  return `<button id="compare-inputs">${icon('refresh')}Compare current files</button>
    <p class="subtle" role="status" id="comparison">Checked Git inputs at ${esc(job.verified_sha256.slice(0,12))}.</p>`;
}

export function bindComparison(job) {
  const control=$('#compare-inputs'), note=$('#comparison');
  if (!control) return;
  control.onclick=async()=>{
    control.disabled=true;
    note.textContent='Checking Git inputs…';
    try {
      const result=await fingerprint(job.project);
      note.textContent=!result.sha256 ? 'Some inputs cannot be compared.' :
        result.sha256===job.verified_sha256 ? 'Git inputs match this run. Ignored files and tools may differ.' :
        'Git inputs have changed. Run the tests again.';
    } catch(error) {note.textContent='Cannot compare this checkout.';failure(error);}
    finally {control.disabled=false;}
  };
}
