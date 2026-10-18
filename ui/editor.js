// Shell for every tool window. Each tool script registers Editors[key] = { title, wide?, mount(ctx) }
// where mount returns { params() } (and optionally valid()). params() is the JSON the host's
// tools::Params expects, tagged with `tool`.
const Editors = {};
const $ = (q, el = document) => el.querySelector(q);

const ui = {
  field(label, inner, out) {
    const f = document.createElement('div');
    f.className = 'field';
    f.innerHTML = `<label><span>${label}</span>${out ? '<output></output>' : ''}</label>`;
    if (typeof inner === 'string') f.insertAdjacentHTML('beforeend', inner); else f.append(inner);
    $('#panel').append(f);
    return f;
  },
  range(label, min, max, value, step = 1, fmt = (v) => v) {
    const f = ui.field(label, `<input type="range" min="${min}" max="${max}" step="${step}" value="${value}">`, true);
    const r = $('input', f), o = $('output', f);
    o.textContent = fmt(+r.value);
    sd.fillRange(r);
    r.addEventListener('input', () => o.textContent = fmt(+r.value));
    return r;
  },
  choice(label, options, value, onChange) {
    const f = ui.field(label, '<div class="wrap"></div>');
    const w = $('.wrap', f);
    const set = (v) => { value = v; [...w.children].forEach((b) => b.classList.toggle('on', b.dataset.v === String(v))); };
    for (const [v, text] of options) {
      const b = document.createElement('button');
      b.dataset.v = v;
      b.textContent = text;
      b.onclick = () => { set(v); onChange && onChange(v); };
      w.append(b);
    }
    set(value);
    return { get: () => value, set };
  },
  toggle(label, checked) {
    const f = ui.field('', `<div class="row"><span class="grow">${label}</span><label class="switch"><input type="checkbox" ${checked ? 'checked' : ''}><span></span></label></div>`);
    return $('input', f);
  },
  tool(icon, title, onClick, on = false) {
    const b = document.createElement('button');
    b.className = 'icon' + (on ? ' on' : '');
    b.innerHTML = icon;
    b.title = title;
    b.onclick = onClick;
    $('#toolbar').append(b);
    return b;
  },
  busy(on) { $('#busy').classList.toggle('on', on); },
  status(t) { $('#status').textContent = t || ''; },
};

let current = null;

sd.on('init', async (m) => {
  const key = m.editor;
  await new Promise((res, rej) => {
    const s = document.createElement('script');
    s.src = `tools/${key}.js`;
    s.onload = res;
    s.onerror = () => rej(new Error('missing editor ' + key));
    document.body.append(s);
  });
  const ed = Editors[key];
  const f = m.files[0];
  $('#title').textContent = m.title;
  $('#subtitle').textContent = m.files.length > 1 ? `${m.files.length} files` : `${f.name} · ${sd.fmtSize(f.size)}`;
  if (ed.wide) $('#body').classList.add('wide');
  if (ed.applyLabel) $('#apply').textContent = ed.applyLabel;
  const ctx = {
    ...m,
    stage: $('#stage'),
    panel: $('#panel'),
    url: (p) => {
      const norm = (s) => s.replace(/\//g, '\\').toLowerCase();
      for (const [host, dir] of Object.entries(m.hosts)) {
        if (norm(p).startsWith(norm(dir) + '\\')) return `https://${host}/` + p.slice(dir.length + 1).split(/[\\/]/).map(encodeURIComponent).join('/');
      }
      return null;
    },
  };
  ui.busy(true);
  try {
    current = await ed.mount(ctx);
  } catch (e) {
    ui.status(e.message);
  }
  ui.busy(false);
});

$('#cancel').onclick = () => sd.post('close');
$('#apply').onclick = async () => {
  if (!current) return;
  if (current.valid && !current.valid()) return;
  const p = await current.params();
  sd.post('apply', { params: p });
};
document.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && (e.ctrlKey || e.target === document.body)) $('#apply').click();
});
