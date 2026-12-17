import { $, bytes, icon, escape as esc, update } from './ui.js';

function workerCount(n, minimum) {
  if (!Number.isInteger(n) || n<1) return '';
  const range = Number.isInteger(minimum) && minimum>0 && minimum<n;
  return (range ? minimum+'–' : '')+n+(n===1?' worker':' workers');
}

function phaseCounts(pool) {
  if (!pool?.phase_workers || !Array.isArray(pool.env)) return '';
  const memory = new Set(pool.memory_limited_phases);
  const tasks = new Set(pool.task_limited_phases);
  const parts = [];
  for (const phase of pool.env) {
    const key = phase?.name;
    const n = pool.phase_workers[key];
    if (!key || !Number.isInteger(n) || n<1) return '';
    const words = key.replace(/_WORKERS$/, '').toLowerCase().replaceAll('_',' ');
    const name = words.charAt(0).toUpperCase()+words.slice(1);
    const limits = [];
    if (memory.has(key)) limits.push('memory');
    if (tasks.has(key)) limits.push('task');
    const hint = limits.length ? ' ('+limits.join(' and ')+' budget)' : '';
    parts.push(name+' '+n+hint);
  }
  return parts.join(' · ');
}

export function preview(form, call) {
  const block = $('#ci-plan',form);
  if (!block) return;
  block.ontoggle = async () => {
    if (!block.open) return;
    const body = $('.ci-body',block);
    body.textContent = 'Reading pipeline…';
    try {
      const plan = await call('ci_plan',{});
      if (!body.isConnected || !block.open) return;
      const pools = new Map(plan.steps.filter(s=>s.worker_pool).map(s=>[s.id,s.worker_pool]));
      const label = id => {
        const threads = plan.thread_plan?.[id];
        const phases = phaseCounts(pools.get(id));
        if (phases) return `${esc(id)} <small>${esc(phases)}</small>`;
        const count = pools.has(id) ? workerCount(threads) :
          (threads>1 ? `${Number(threads)} threads` : '');
        return count ? `${esc(id)} (${count})` : esc(id);
      };
      const stages = plan.waves.map((group,i) =>
        `<li><span>Wave ${i+1}</span><b>${group.map(label).join(', ')}</b></li>`);
      body.innerHTML = `<ol class="ci-waves">${stages.join('')}</ol>
        <small>${plan.steps.length} ${plan.steps.length===1?'step':'steps'} · up to ${Math.max(...plan.waves.map(group=>group.length))} in a wave.
        Independent steps can start earlier when CPU time is available.</small>`;
    } catch {
      body.textContent = 'Preview unavailable. Check .aos/ci.json and available resources with aos ci plan.';
    }
  };
}

const labels = {
  pending:['clock','Waiting'],running:['running','Running'],passed:['check','Passed'],
  failed:['alert','Failed'],skipped:['stop','Skipped']
};
const cache = {built:'Built',hit:'Reused',joined:'Shared',uncached:'Uncached',fresh:'Fresh'};

export function showResources(steps, usage, worker, cores) {
  const box=$('#ci-resources');
  if (!box) return;
  const artifacts=steps.filter(step=>step.artifact);
  const hits=artifacts.filter(step=>['hit','joined'].includes(step.artifact)).length;
  const cpu=usage?.wall_usec ? usage.cpu_usec/usage.wall_usec :
    Number.isFinite(worker?.cpu_percent) ? worker.cpu_percent*cores/100 : null;
  const memory=usage?usage.peak_anonymous_bytes:worker?.anonymous_bytes;
  const entries=[
    ['chip',usage?'Avg. CPU':'CPU',Number.isFinite(cpu)?cpu.toFixed(2)+' cores':'—',
      'CPU time used by the worker, in cores'],
    ['memory',usage?'Peak RAM':'RAM',Number.isFinite(memory)?bytes(memory):'—',
      'Sampled worker memory, excluding file cache'],
    ['disk','Artifacts',artifacts.length?`${hits}/${artifacts.length} reused`:'None',
      'Verified cache hits and shared builds']
  ];
  box.hidden=!worker && !usage && !artifacts.length;
  if (!box.hidden) update(box,entries.map(([glyph,label,value,note])=>
    `<div title="${note}"><dt>${icon(glyph)}${label}</dt><dd>${esc(value)}</dd></div>`).join(''));
}

function groupSummary(step,elapsed) {
  const data=step.suite;
  if (!data) return '';
  const count=Number.isInteger(data.reported_tests)?`${data.reported_tests} tests`:'';
  const timing=ms=>elapsed({elapsed_ms:ms});
  const offset=Number.isSafeInteger(data.first_difference) && data.first_difference>0
    ? ` · output differs at byte ${data.first_difference}` : '';
  const failure=data.first_failure && `First failure ${data.first_failure}${offset}`;
  if (step.state==='running') {
    const failures=data.finished-data.passed;
    return [failure,`${data.finished}/${data.groups} groups`,failures?`${failures} failed`:count]
      .filter(Boolean).join(' · ');
  }
  const slow=data.groups>1 && data.slowest;
  const cpu=slow?.cpu_ms>0 ? timing(slow.cpu_ms)
    : Number.isSafeInteger(slow?.cpu_us) && slow.cpu_us>0 && slow.cpu_us<1000
      ? `${slow.cpu_us} µs` : '';
  const peak=Number.isSafeInteger(slow?.peak_rss_kib) && slow.peak_rss_kib>0
    ? ` · ${Math.ceil(slow.peak_rss_kib/1024)} MiB peak RSS` : '';
  const us=slow?.elapsed_us;
  const detail=Number.isSafeInteger(us) && us>=0
    ? `Slowest ${slow.id} ${us<1000 ? us+' µs' : timing(Math.floor(us/1000))}`+
      (cpu ? ` (${cpu} CPU)` : '')+peak : '';
  const fixture=data.fixture;
  const kind=fixture?.read_only
    ? (fixture.shared?'shared read-only fixture':'private read-only fixture')
    : (fixture?.shared?'fixture · shared reads, private writes':'fixture');
  return [
    failure,
    step.state==='failed' && `${data.passed}/${data.groups} groups passed`,
    count,data.stdout_checks>0 && `${data.stdout_checks} output check${data.stdout_checks===1?'':'s'}`,
    Number.isFinite(fixture?.setup_ms) && `${timing(fixture.setup_ms)} ${kind}`,
    Number.isFinite(data.execution_ms) && `${timing(data.execution_ms)} execution`,
    Number.isSafeInteger(data.lower_bound_us) && data.lower_bound_us>=1000 &&
      data.lower_bound_us<(data.execution_ms+1)*1000 && `${timing(Math.floor(data.lower_bound_us/1000))} scheduling floor`,
    !failure && detail
  ].filter(Boolean).join(' · ');
}

export function showSteps(node, steps, elapsed) {
  if (!node || !steps?.length) return;
  const counts={done:0, failed:0};
  const rows=steps.map((step,i)=>{
    const [glyph,label]=Object.hasOwn(labels,step.state)?labels[step.state]:labels.pending;
    if (step.state==='failed') counts.failed++;
    if (!['running','pending'].includes(step.state)) counts.done++;
    const extra=Object.hasOwn(cache,step.artifact)?cache[step.artifact]:'';
    const timing=step.elapsed_ms==null?'':elapsed(step);
    const running=step.state==='running' && step.started;
    const hint=step.blocked_by ? `Needs ${step.blocked_by}` : groupSummary(step,elapsed) || [
      step.test_detail || (Number.isInteger(step.reported_tests) && `${step.reported_tests} tests`),
      Number.isInteger(step.overlap_cpu_percent) && `Started at ${step.overlap_cpu_percent}% CPU use`,
      workerCount(step.workers,step.min_workers) || (step.threads>1 && `${step.threads} threads`),
      step.scratch==='tmpfs' && 'RAM scratch'
    ].filter(Boolean).join(' · ');
    return `<li>
      <span class="ci-icon ${esc(step.state)}">${icon(glyph)}</span>
      <span class="ci-name"><b>${esc(step.id)}</b>${hint?`<small>${esc(hint)}</small>`:''}</span>
      <span class="ci-state ${esc(step.state)}">${label}</span>
      <span class="ci-duration"${running?` data-clock="${i}"`:''}>${[extra,timing].filter(Boolean).map(esc).join(' · ')}</span>
    </li>`;
  });
  const failed=counts.failed ? `<strong>${counts.failed} failed</strong> · `:'';
  const compact=steps.length>7;
  const status=`<div class="section-title"><h3>Steps</h3><span role="status">${failed}${counts.done} of ${steps.length} finished</span></div>`;
  const list=`<ol class="ci-steps" id="step-rows">${rows.join('')}</ol>`;
  update(node,status+list+(compact?'<button class="text" aria-controls="step-rows" aria-expanded="false"></button>':''));
  if (compact) foldSteps(node,steps);
  // Only live clocks change every second. Leave step markup and focus alone.
  for (const cell of node.querySelectorAll('[data-clock]')) {
    const value=elapsed(steps[cell.dataset.clock]);
    if (cell.textContent!==value) cell.textContent=value;
  }
}

// Keep a long graph navigable while surfacing failures and work in flight.
function foldSteps(node, steps) {
  const button=$('button',node);
  if (button.onclick) return;
  const priority=['failed','running','pending','skipped','passed'];
  const ranked=steps.map((step,i)=>({i,rank:priority.indexOf(step.state)}));
  ranked.sort((a,b)=>a.rank-b.rank || (a.rank>2?b.i-a.i:a.i-b.i));
  const visible=new Set(ranked.slice(0,6).map(row=>row.i));
  function fold() {
    const expanded=node.dataset.expanded==='yes';
    node.querySelectorAll('li').forEach((li,i)=>{li.hidden=!expanded && !visible.has(i);});
    button.setAttribute('aria-expanded',String(expanded));
    button.textContent=expanded?'Show fewer steps':`Show all ${steps.length} steps`;
  }
  button.onclick=()=>{
    node.dataset.expanded=node.dataset.expanded==='yes'?'no':'yes';
    fold();
  };
  fold();
}
