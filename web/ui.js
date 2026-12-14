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
export const stamp = at => new Date(at * 1000).toLocaleTimeString('en-GB');
export const date = at => new Date(at * 1000).toLocaleString(undefined, {month:'short',day:'numeric',hour:'numeric',minute:'2-digit'});
let toastTimer;
export function failure(error) {
  const toast = $('#toast');
  toast.textContent = error.message || String(error);
  toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {toast.hidden = true;}, 6000);
}
export function update(node, html) {
  if (node && node.dataset.render !== html) {
    node.innerHTML = html;
    node.dataset.render = html;
  }
}
