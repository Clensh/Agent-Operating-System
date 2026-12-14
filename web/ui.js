export const $ = (selector, root=document) => root.querySelector(selector);
export const escape = value => String(value ?? '').replace(/[&<>"']/g, c =>
  ({'&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;'})[c]);
export const icon = name => `<svg class="icon" aria-hidden="true"><use href="icons.svg#${name}"/></svg>`;
export const button = (action, text, glyph, kind='') =>
  `<button type="button" class="${kind}" data-action="${action}">${glyph ? icon(glyph) : ''}${escape(text)}</button>`;

export function bytes(n, places=1) {
  if (!Number.isFinite(n)) return 'Unavailable';
  const unit = n > 0 ? Math.min(4, Math.floor(Math.log(n)/Math.log(1024))) : 0;
  return (n/1024**unit).toFixed(unit ? places : 0) + ' ' + ['B','KiB','MiB','GiB','TiB'][unit];
}
export function duration(seconds) {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return s + 's';
  const h = Math.floor(s/3600), m = Math.floor(s%3600/60);
  if (h < 1) return m+'m '+s%60+'s';
  if (h < 24) return h+'h '+m+'m';
  return Math.floor(h/24)+'d '+h%24+'h';
}
const clock = new Intl.DateTimeFormat('en-GB', {timeStyle:'medium'});
const calendar = new Intl.DateTimeFormat(undefined, {month:'short',day:'numeric',hour:'numeric',minute:'2-digit'});
export const stamp = at => clock.format(at * 1000);
export const date = at => calendar.format(at * 1000);

export function text(selector, value) {
  const node = $(selector);
  if (node.textContent !== value) node.textContent = value;
}
let toastTimer;
export function failure(error) {
  const toast = $('#toast');
  toast.textContent = error.message || String(error);
  toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {toast.hidden = true;}, 6000);
}
// Keep generated markup out of HTML attributes, especially job output and diffs.
const rendered = new WeakMap();
export const invalidate = node => rendered.delete(node);
export function update(node, html) {
  if (node && rendered.get(node) !== html) {
    node.innerHTML = html;
    rendered.set(node, html);
  }
}
