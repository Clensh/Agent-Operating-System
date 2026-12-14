import { $, icon, escape as esc, update } from './ui.js';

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
      const label = id => {
        const threads = plan.thread_plan?.[id];
        return threads > 1 ? `${esc(id)} (${Number(threads)} threads)` : esc(id);
      };
      const stages = plan.waves.map((group,i) =>
        `<li><span>Wave ${i+1}</span><b>${group.map(label).join(', ')}</b></li>`);
      body.innerHTML = `<ol class="ci-waves">${stages.join('')}</ol>
        <small>${plan.steps.length} ${plan.steps.length===1?'step':'steps'} · up to ${Math.max(...plan.waves.map(group=>group.length))} in a wave.
        Ready steps can start as soon as their dependencies pass.</small>`;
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

export function showSteps(node, steps, elapsed) {
  if (!node || !steps?.length) return;
  const rows = steps.map(step => {
    const [glyph,label]=Object.hasOwn(labels,step.state)?labels[step.state]:labels.pending;
    const extra=Object.hasOwn(cache,step.artifact)?cache[step.artifact]:'';
    const timing=step.elapsed_ms==null?'':elapsed(step);
    return `<li>
      <span class="ci-icon ${esc(step.state)}">${icon(glyph)}</span>
      <b>${esc(step.id)}</b>
      <span class="ci-state ${esc(step.state)}">${label}</span>
      <span class="ci-duration">${[extra,timing].filter(Boolean).map(esc).join(' · ')}</span>
    </li>`;
  });
  const done=steps.filter(s=>!['running','pending'].includes(s.state)).length;
  update(node,`<div class="section-title"><h3>Steps</h3><span role="status">${done} of ${steps.length} finished</span></div>
    <ol class="ci-steps">${rows.join('')}</ol>`);
}
