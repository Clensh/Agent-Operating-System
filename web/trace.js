import { $, bytes, stamp, icon, text } from './ui.js';

let rows = [];
let metric = 'cpu';
let pinned = null;
const pc = n => Number.isFinite(n) ? n.toFixed(1)+'%' : '—';
const memory = m => m.mem_total ? 100 * (1-m.mem_free/m.mem_total) : null;

export const trace = `
<section class="instrument" aria-label="Live machine resources">
  <div class="scope">
    <div class="section-title">
      <h2>Performance</h2>
      <span class="timeframe">Last 60 seconds</span>
    </div>
    <div class="plot" tabindex="0" role="group" aria-label="Processor history. Use the arrow keys to inspect samples.">
      <div id="axis"></div>
      <div class="paper">
        <svg id="wave" viewBox="0 0 600 180" preserveAspectRatio="none" aria-hidden="true">
          <defs>
            <linearGradient id="wash" x1="0" x2="0" y1="0" y2="1">
              <stop stop-color="currentColor" stop-opacity=".22"/>
              <stop offset="1" stop-color="currentColor" stop-opacity=".02"/>
            </linearGradient>
          </defs>
          <path id="area" fill="url(#wash)"/>
          <path id="reading" fill="none" stroke="currentColor" stroke-width="2.1" vector-effect="non-scaling-stroke" stroke-linecap="round" stroke-linejoin="round"/>
        </svg>
        <div id="tip-line" hidden></div><div id="tip" hidden></div>
        <div class="time-axis"><span>−60s</span><span>−45s</span><span>−30s</span><span>−15s</span><span>Now</span></div>
      </div>
    </div>
    <div class="flow">
      <span>${icon('receive')}Received <b id="rx">—</b></span><span>${icon('send')}Sent <b id="tx">—</b></span>
    </div>
  </div>
  <div class="readings">
    <button class="reading" data-metric="cpu" aria-pressed="true">
      <span>${icon('chip')}CPU<strong id="cpu"></strong></span>
      <small id="cores"></small>
    </button>
    <button class="reading" data-metric="memory" aria-pressed="false">
      <span>${icon('memory')}Memory<strong id="memory"></strong></span>
      <small id="ram"></small>
    </button>
    <a class="reading disk" href="#system">
      <span>${icon('disk')}Workspace disk<strong id="disk"></strong></span>
      <progress aria-label="Workspace disk usage" max="100"></progress>
      <small id="storage"></small>
    </a>
  </div>
</section>`;

export function seed(points) {
  const unique = new Map([...points, ...rows].map(row => [row.at, row]));
  rows = [...unique.values()].sort((a,b) => a.at-b.at).slice(-60);
  draw();
}

export function record({at,metrics:m}) {
  const p = {at, cpu:m.cpu, memory:memory(m)};
  if (rows.at(-1)?.at === at) rows.pop();
  if (rows.at(-1)?.at > at) rows = [];
  rows.push(p);
  rows = rows.filter(r => at-r.at < 60);
  draw();
}

export function readings(m) {
  text('#cpu', pc(m.cpu));
  text('#memory', pc(memory(m)));
  text('#cores', `${m.cores} vCPU · ${m.load.toFixed(2)} load`);
  text('#ram', bytes(m.mem_total-m.mem_free) + ' of ' + bytes(m.mem_total));
  const used = m.disk_total ? 100 * (1-m.disk_free/m.disk_total) : null;
  text('#disk', pc(used));
  const bar=$('.disk progress');
  if (used===null) bar.removeAttribute('value');
  else if (!bar.hasAttribute('value') || bar.value!==used) bar.value=used;
  text('#storage', bytes(m.disk_free)+' free of '+bytes(m.disk_total));
  text('#rx', bytes(m.read_bps)+'/s');
  text('#tx', bytes(m.write_bps)+'/s');
}

function inspect(x) {
  const tip = $('#tip'), ruler = $('#tip-line');
  pinned = x;
  if (!tip || !rows.length) return;
  const last = rows.at(-1).at;
  const sample = rows.find(row => row.at===last-Math.round((1-x)*60));
  tip.hidden = ruler.hidden = x===null || !sample;
  if (!tip.hidden) {
    tip.textContent = stamp(sample.at) + ' · ' + pc(sample[metric]);
    tip.style.left = (x*100)+'%';
    tip.style.translate = (x > .6 ? '-105%' : '5%')+' 0';
    ruler.style.left = (x*100)+'%';
  }
}

function draw() {
  const chart = $('#wave');
  if (!chart || !rows.length) return;
  const last = rows.at(-1).at;
  const max = Math.max(...rows.map(p=>p[metric] || 0));
  const top = [4,8,16,24,40,60,80,100].find(x => x >= max) || 100;
  const axis = $('#axis');
  if (axis.dataset.max !== String(top)) {
    axis.innerHTML = [4,3,2,1,0].map(i=>`<span>${i*top/4}%</span>`).join('');
    axis.dataset.max = top;
  }
  let line = '', fill = '', first, previous;
  for (const point of rows) {
    if (point[metric] == null) continue;
    const x = 600 - (last-point.at)*10;
    const y = (180 * (1-point[metric]/top)).toFixed(1);
    const gap = previous === undefined || x-previous > 15;
    if (gap) {
      if (previous !== undefined) fill += `L${previous},180H${first}Z`;
      first = x;
    }
    const next = `${gap?'M':'L'}${x},${y}`;
    line += next;
    fill += next;
    previous = x;
  }
  $('#reading').setAttribute('d', line);
  $('#area').setAttribute('d', line ? fill + `L${previous},180H${first}Z` : '');
  inspect(pinned);
}

export function traceControls() {
  const plot = $('.plot'), paper = $('.paper');
  pinned = null;
  function select(key){
    metric = key;
    for (const el of document.querySelectorAll('[data-metric]')) el.setAttribute('aria-pressed',el.dataset.metric === metric);
    plot.setAttribute('aria-label', (metric==='cpu'?'CPU':'Memory') + ' history. Use arrow keys to inspect samples.');
    plot.classList.toggle('memory', metric==='memory');
    draw();
  }
  select(metric);
  for (const el of document.querySelectorAll('[data-metric]')) el.onclick = () => select(el.dataset.metric);
  const bound = x => Math.max(0,Math.min(x,1));
  let box = null, frame = 0, pendingX = 0;
  paper.onpointerenter = () => { box = paper.getBoundingClientRect(); };
  paper.onpointermove = event => {
    pendingX = event.clientX;
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      const rect = box && box.width ? box : (box = paper.getBoundingClientRect());
      if (rect.width) inspect(bound((pendingX - rect.x)/rect.width));
    });
  };
  paper.onpointerleave = plot.onblur = () => {
    box = null;
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    inspect(null);
  };
  plot.onkeydown = event => {
    if (event.key==='Escape') inspect(null);
    if (!['ArrowLeft','ArrowRight'].includes(event.key)) return;
    event.preventDefault();
    inspect(bound((pinned ?? 1)+(event.key==='ArrowLeft'?-1:1)/60));
  };
}
