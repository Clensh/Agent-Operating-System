const base = '/api/';
const storage = 'aos-session';
let key = sessionStorage.getItem(storage);
let grant = location.hash.startsWith('#grant.') ? location.hash.slice(1) : null;
export const launchT3=Boolean(grant) && location.search==='?launch=t3';
if (grant) history.replaceState(null, '', location.pathname);

export async function connect(code=grant) {
  grant=null;
  if (code) {
    const res = await fetch('/api/claim', {
      method: 'POST', headers: { Authorization: 'Bearer ' + code }, cache: 'no-store'
    });
    if (!res.ok) throw new Error('This code has expired or was already used. Request a new one.');
    key = (await res.json()).key;
    sessionStorage.setItem(storage, key);
  }
  if (!key) throw new Error('Open the Agent OS launcher or enter a one-time code from SSH.');
}

export async function request(path, data, signal) {
  const options = {headers: {Authorization:'Bearer ' + key}, cache:'no-store', signal};
  if (data !== undefined) {
    options.method = 'POST';
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(data);
  }
  const res = await fetch(base + path, options);
  if (res.status === 401) {
    sessionStorage.removeItem(storage);
    throw new Error('Your session expired. Open Agent OS again from your computer.');
  }
  if (!res.ok) {
    const body = await res.json().catch(() => ({}));
    throw new Error(body.error || 'Could not reach the service. Try again.');
  }
  return res;
}

export async function api(path, data, signal) {
  return (await request(path, data, signal)).json();
}

export async function events(sample, disconnected) {
  let delay = 500;
  for (;;) {
    try {
      const connection = new AbortController();
      let watchdog;
      const arm = () => {
        clearTimeout(watchdog);
        watchdog = setTimeout(() => connection.abort(), 12000);
      };
      arm();
      try {
        const res = await request('events', undefined, connection.signal);
        const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
        let pending = '';
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          arm();
          delay = 500;
          pending += value;
          const frames = pending.split('\n\n');
          pending = frames.pop();
          for (const frame of frames) {
            if (frame.startsWith('data:')) sample(JSON.parse(frame.slice(5)));
          }
        }
      } finally { clearTimeout(watchdog); }
    } catch (error) {
      if (!sessionStorage.getItem(storage)) { disconnected(error.message); return; }
    }
    disconnected();
    await new Promise(resolve => setTimeout(resolve, delay));
    delay = Math.min(delay * 2, 8000);
  }
}

export function popup() {
  const target = window.open('about:blank', '_blank');
  if (target) { target.opener = null; target.document.title = 'Connecting…'; }
  return target;
}
