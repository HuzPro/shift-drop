Editors.channels = {
  async mount(ctx) {
    const file = ctx.files[0];
    const st = { mono: false, left: 0, right: 0, swap: false };
    const info = await sd.call('media_probe', file.path).catch(() => null);
    const MIN = -24, MAX = 12;

    const stage = ui.el('div', 'lr glass rise', `<div class="meters">
      <div class="ch" data-c="L"><div class="m"><div class="lvl"></div></div><b>L</b><span></span></div>
      <div class="link"><span class="ico swap">&#xE8AB;</span><span class="mono">Mono</span></div>
      <div class="ch" data-c="R"><div class="m"><div class="lvl"></div></div><b>R</b><span></span></div></div>
      <p class="dim"></p>`);
    ctx.stage.append(stage);
    const [L, R] = stage.querySelectorAll('.ch');
    const caption = $('p', stage);

    const mono = ui.toggle('Mix down to mono', false);
    mono.addEventListener('change', () => { st.mono = mono.checked; swap.disabled = st.mono; paint(); });
    const bi = (r) => {
      const z = (0 - MIN) / (MAX - MIN) * 100, p = (+r.value - MIN) / (MAX - MIN) * 100;
      r.classList.add('bi');
      r.style.setProperty('--a', Math.min(z, p) + '%');
      r.style.setProperty('--b', Math.max(z, p) + '%');
    };
    const fmt = (v) => (v > 0 ? '+' : v < 0 ? '−' : '') + Math.abs(v) + ' dB';
    const left = ui.range('Left volume', MIN, MAX, 0, 0.5, fmt);
    const right = ui.range('Right volume', MIN, MAX, 0, 0.5, fmt);
    for (const [r, k] of [[left, 'left'], [right, 'right']]) {
      bi(r);
      r.title = 'Double-click to reset';
      r.addEventListener('input', () => { st[k] = +r.value; bi(r); paint(); });
      r.addEventListener('dblclick', () => ui.setRange(r, 0));
    }
    const swap = ui.toggle('Swap left and right', false);
    swap.addEventListener('change', () => { st.swap = swap.checked; paint(); });
    ui.note(info && info.audio_channels === 1 ? 'This file is already mono, so left and right carry the same sound.' : 'Boost or cut one side to fix a lopsided recording. Double-click a slider to reset it.');

    // dB to a bar height: 0 dB sits at 70%
    const h = (db) => ui.clamp(Math.pow(10, db / 20) * 70, 3, 100);
    function paint() {
      let l = st.left, r = st.right;
      if (st.swap && !st.mono) [l, r] = [r, l];
      const lh = h(l), rh = h(r), avg = (lh + rh) / 2;
      $('.lvl', L).style.height = (st.mono ? avg : lh) + '%';
      $('.lvl', R).style.height = (st.mono ? avg : rh) + '%';
      $('span', L).textContent = fmt(st.mono ? Math.round((st.left + st.right) / 2 * 2) / 2 : l);
      $('span', R).textContent = fmt(st.mono ? Math.round((st.left + st.right) / 2 * 2) / 2 : r);
      stage.classList.toggle('is-mono', st.mono);
      stage.classList.toggle('is-swap', st.swap && !st.mono);
      caption.textContent = st.mono ? 'Both speakers play the same mixed sound.' : st.swap ? 'What was on the left now plays on the right.' : 'Each speaker keeps its own sound.';
      ui.status([st.mono ? 'Mono' : st.swap ? 'Swapped' : 'Stereo', st.left ? `left ${fmt(st.left)}` : '', st.right ? `right ${fmt(st.right)}` : ''].filter(Boolean).join(' · '));
      ui.check();
    }
    paint();

    return {
      params: () => ({ tool: 'channels', mono: st.mono, left_db: st.left, right_db: st.right, swap: st.swap && !st.mono }),
      valid: () => st.mono || st.swap || st.left !== 0 || st.right !== 0 || 'Change a setting to adjust the channels',
    };
  },
};
