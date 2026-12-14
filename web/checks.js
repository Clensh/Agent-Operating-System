import { $, icon, escape as esc, failure } from './ui.js';
import { api } from './client.js';

export const names = {
  map:'Map project', check_diff:'Check diff', verify_git:'Verify Git objects',
  test_rust:'Run Rust tests', test_python:'Run Python tests', test_npm:'Run npm test'
};
const runners = {
  test_rust:'Cargo runs locked tests.',
  test_python:'Python discovers unittest tests in tests/ or the project root.',
  test_npm:'npm runs the project test script in offline mode.'
};
const help = 'Checks run on the server, even after you disconnect.';
const fingerprint = project => api('tool',{project, tool:'git_fingerprint', args:{}});

export function jobForm(){
  return `<form id="submit-job">
    <label for="job-type">Run a check</label>
    <div class="inline"><select id="job-type" name="task" aria-describedby="task-help">
      ${Object.entries(names).map(([value,label])=>`<option value="${value}">${label}</option>`).join('')}
    </select><button class="primary">${icon('play')}Run</button></div>
    <label id="guard" hidden><input type="checkbox" name="guard"> Require unchanged Git inputs</label>
    <small id="task-help">${help}</small>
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

export function bindCheck(project, openJob) {
  const form=$('#submit-job');
  const select=$('#job-type',form);
  const guard=$('#guard',form);
  const box=$('input',guard);
  select.onchange=()=>{
    const runner=runners[select.value];
    guard.hidden=!runner;
    $('#task-help',form).textContent=runner ? runner+' Use only code you trust.' : help;
  };
  form.onsubmit=async event=>{
    event.preventDefault();
    const button=$('button',form);
    if (button.disabled) return;
    button.disabled=select.disabled=box.disabled=true;
    try {
      const job=await submit(project,select.value,!guard.hidden && box.checked);
      if (form.isConnected) openJob(job);
    } catch(error) { failure(error); }
    finally {button.disabled=select.disabled=box.disabled=false;}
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
