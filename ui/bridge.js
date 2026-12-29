// Talks to the ShiftDrop host over WebView2's postMessage.
const sd = (() => {
  const waiting = new Map();
  const handlers = {};
  let next = 1;
  const wv = window.chrome && window.chrome.webview;

  function post(t, data = {}) {
    if (wv) wv.postMessage(JSON.stringify({ t, ...data }));
  }

  // Calls a back-end helper; resolves with its value or rejects with its message.
  function call(fn, ...args) {
    const id = next++;
    return new Promise((resolve, reject) => {
      waiting.set(id, { resolve, reject });
      post('call', { id, fn, args });
    });
  }

  function on(t, fn) { handlers[t] = fn; }

  if (wv) wv.addEventListener('message', (e) => {
    const m = typeof e.data === 'string' ? JSON.parse(e.data) : e.data;
    if (m.t === 'result') {
      const w = waiting.get(m.id);
      if (!w) return;
      waiting.delete(m.id);
      m.ok ? w.resolve(m.value) : w.reject(new Error(m.error));
      return;
    }
    if (m.t === 'theme') applyTheme(m);
    if (handlers[m.t]) handlers[m.t](m);
  });

  function applyTheme(m) {
    const r = document.documentElement;
    r.classList.toggle('dark', !!m.dark);
    r.classList.toggle('solid', !!m.solid);
    r.style.setProperty('--accent1', m.accent1);
    r.style.setProperty('--accent2', m.accent2);
  }

  function toast(text, ms = 1600) {
    let el = document.querySelector('.toast');
    if (!el) { el = document.createElement('div'); el.className = 'toast glass'; document.body.append(el); }
    el.textContent = text;
    el.classList.add('show');
    clearTimeout(el._t);
    el._t = setTimeout(() => el.classList.remove('show'), ms);
  }

  // Keeps a range input's filled track in sync with its value.
  function fillRange(input) {
    const upd = () => {
      const p = (input.value - input.min) / (input.max - input.min) * 100;
      input.style.setProperty('--fill', p + '%');
    };
    input.addEventListener('input', upd);
    upd();
  }

  const fmtSize = (b) => {
    const u = ['bytes', 'KB', 'MB', 'GB'];
    let i = 0;
    while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
    return i === 0 ? `${b} bytes` : `${b < 10 ? b.toFixed(1) : Math.round(b)} ${u[i]}`;
  };
  const fmtTime = (s) => {
    if (!isFinite(s)) return '0:00';
    const h = Math.floor(s / 3600), m = Math.floor(s % 3600 / 60), sec = s % 60;
    const ss = sec.toFixed(1).padStart(4, '0');
    return h ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
  };

  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !e.defaultPrevented) post('close'); });
  document.addEventListener('contextmenu', (e) => { if (!e.target.closest('input, textarea')) e.preventDefault(); });
  window.addEventListener('DOMContentLoaded', () => post('ready'));

  return { post, call, on, toast, fillRange, fmtSize, fmtTime };
})();
