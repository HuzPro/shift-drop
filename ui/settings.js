let S = null;
let save = null;

const $ = (q, el = document) => el.querySelector(q);
const $$ = (q, el = document) => [...el.querySelectorAll(q)];

function changed() {
  clearTimeout(save);
  save = setTimeout(() => sd.post('save', { settings: S }), 220);
}

function seg(id, get, set) {
  const el = $('#' + id);
  const paint = () => $$('button', el).forEach((b) => b.classList.toggle('on', b.dataset.v === String(get())));
  $$('button', el).forEach((b) => b.onclick = () => { set(b.dataset.v); paint(); changed(); });
  paint();
}

$$('nav button[data-s]').forEach((b) => b.onclick = () => {
  $$('nav button[data-s]').forEach((x) => x.classList.toggle('on', x === b));
  $$('section').forEach((s) => {
    const on = s.dataset.s === b.dataset.s;
    s.classList.toggle('on', on);
    s.classList.toggle('rise', on);
  });
});

const KEY_NAMES = ['Shift', 'Ctrl', 'Alt', 'Off'];

sd.on('init', (m) => {
  S = m.settings;
  $('#ver').textContent = 'Version ' + m.version;
  $('#startup').checked = m.startup;
  $('#startup').onchange = (e) => sd.post('startup', { on: e.target.checked });

  $$('[data-k]').forEach((i) => {
    i.checked = !!S[i.dataset.k];
    i.onchange = () => { S[i.dataset.k] = i.checked; changed(); };
  });
  $$('[data-pk]').forEach((i) => {
    i.checked = !!S.prefs[i.dataset.pk];
    i.onchange = () => { S.prefs[i.dataset.pk] = i.checked; changed(); };
  });
  $$('input[type=range][data-p]').forEach((r) => {
    const out = r.nextElementSibling;
    r.value = S.prefs[r.dataset.p];
    out.textContent = r.value;
    sd.fillRange(r);
    r.oninput = () => { out.textContent = r.value; S.prefs[r.dataset.p] = +r.value; changed(); };
  });

  // keys: picking a key already used by another wheel swaps them
  $$('select[data-key]').forEach((sel) => {
    sel.innerHTML = KEY_NAMES.map((k) => `<option>${k}</option>`).join('');
    sel.value = S.keys[sel.dataset.key];
    sel.onchange = () => {
      const was = S.keys[sel.dataset.key];
      const now = sel.value;
      if (now !== 'Off') for (const k in S.keys) if (k !== sel.dataset.key && S.keys[k] === now) S.keys[k] = was;
      S.keys[sel.dataset.key] = now;
      $$('select[data-key]').forEach((x) => x.value = S.keys[x.dataset.key]);
      changed();
    };
  });

  const hk = $('#hotkey');
  const paintHk = () => hk.innerHTML = S.hotkey
    ? `<span class="keycap">${S.hotkey.split('+').map((k) => `<kbd>${k}</kbd>`).join('')}</span>` : '<span class="dim">Off. Click to set</span>';
  paintHk();
  hk.onclick = () => {
    hk.classList.add('rec');
    hk.innerHTML = '<span class="dim">Press a shortcut…</span>';
    const onKey = (e) => {
      e.preventDefault();
      if (['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) return;
      const parts = [];
      if (e.ctrlKey) parts.push('Ctrl');
      if (e.altKey) parts.push('Alt');
      if (e.shiftKey) parts.push('Shift');
      if (e.metaKey) parts.push('Win');
      let k = e.key === ' ' ? 'Space' : e.key.length === 1 ? e.key.toUpperCase() : e.key;
      if (!parts.length || !(/^[A-Z0-9]$/.test(k) || /^F\d{1,2}$/.test(k) || ['Space', 'Enter', 'Tab'].includes(k))) {
        sd.toast('Use Ctrl, Alt, Shift or Win with a letter, number, F-key or Space');
        return;
      }
      if (e.key === 'Escape') parts.length = 0;
      S.hotkey = [...parts, k].join('+');
      document.removeEventListener('keydown', onKey, true);
      hk.classList.remove('rec');
      paintHk();
      changed();
    };
    document.addEventListener('keydown', onKey, true);
  };
  $('#hotkey-off').onclick = () => { S.hotkey = ''; paintHk(); changed(); };

  seg('theme', () => S.theme, (v) => { S.theme = v; sd.post('preview_theme', { settings: S }); });
  seg('level', () => S.prefs.compress_level, (v) => S.prefs.compress_level = v);
  seg('dpi', () => S.prefs.pdf_dpi, (v) => S.prefs.pdf_dpi = +v);
  seg('mp3', () => S.prefs.mp3_kbps, (v) => S.prefs.mp3_kbps = +v);
  seg('gif', () => S.prefs.gif_fps, (v) => S.prefs.gif_fps = +v);

  const sw = $('#swatches');
  const paintSw = () => {
    sw.innerHTML = '';
    for (const c of m.colourways) {
      const b = document.createElement('button');
      b.className = 'swatch' + (c.name === S.colourway ? ' on' : '');
      b.title = c.label;
      b.style.background = `linear-gradient(180deg, ${c.a1}, ${c.a2})`;
      b.onclick = () => { S.colourway = c.name; paintSw(); changed(); sd.post('preview_theme', { settings: S }); };
      sw.append(b);
    }
    $('#cwname').textContent = m.colourways.find((c) => c.name === S.colourway)?.label || '';
  };
  paintSw();

  const outseg = $('#outseg');
  const paintOut = () => {
    $$('button', outseg).forEach((b) => b.classList.toggle('on', (b.dataset.v === 'folder') === !!S.output_dir));
    $('#outdesc').innerHTML = S.output_dir ? `<span class="path" title="${S.output_dir}">${S.output_dir}</span>` : 'Beside the original file.';
  };
  $$('button', outseg).forEach((b) => b.onclick = async () => {
    if (b.dataset.v === 'beside') S.output_dir = null;
    else {
      const p = await sd.call('pick_folder');
      if (!p) return;
      S.output_dir = p;
    }
    paintOut();
    changed();
  });
  paintOut();

  const key = (id) => JSON.stringify(id);
  const hidden = () => new Set(S.hidden.map(key));
  for (const [group, list] of Object.entries(m.wedges)) {
    const box = $('#w-' + group);
    box.innerHTML = '';
    for (const w of list) {
      const c = document.createElement('button');
      c.className = 'chip' + (hidden().has(key(w.id)) ? ' off' : '');
      c.textContent = w.label;
      c.onclick = () => {
        const k = key(w.id);
        if (hidden().has(k)) S.hidden = S.hidden.filter((x) => key(x) !== k);
        else S.hidden.push(w.id);
        c.classList.toggle('off');
        changed();
      };
      box.append(c);
    }
  }
  $('#logs').onclick = () => sd.post('open_logs');
  $('#tour').onclick = () => sd.post('tour');
});

sd.on('saved', () => sd.toast('Saved'));
