Editors.trim_media = {
  async mount(ctx) {
    const audio = ctx.kind === 'Audio';
    const m = await ui.media(ctx, { ranges: 'one', shade: true, onChange: () => sync() });
    const d = m.dur, MIN = Math.min(0.1, d / 2);
    const r = { start: 0, end: d };
    m.tl.ranges = [r];
    m.tl.render();

    const set = (start, end) => {
      r.start = ui.clamp(start, 0, d - MIN);
      r.end = ui.clamp(end, r.start + MIN, d);
      m.tl.render();
      sync();
    };
    const sIn = ui.tcField('Start', (t) => { set(t, r.end); m.pause(); m.seek(r.start); });
    const eIn = ui.tcField('End', (t) => { set(r.start, t); m.pause(); m.seek(r.end); });
    ui.pair(sIn.el, eIn.el);
    const marks = ui.field('', '<div class="pair"><button title="Start at the playhead (I)">Start here</button><button title="End at the playhead (O)">End here</button></div>');
    const [inB, outB] = marks.querySelectorAll('button');
    const setIn = () => set(m.t, r.end > m.t + MIN ? r.end : d);
    const setOut = () => set(r.start < m.t - MIN ? r.start : 0, m.t);
    inB.onclick = setIn;
    outB.onclick = setOut;
    const keep = ui.field('Keeping', '<div class="big"><b></b><span class="dim"></span></div>');
    const silence = audio ? ui.toggle('Trim silence at both ends', false) : null;
    if (silence) silence.addEventListener('change', () => ui.check());
    ui.note(`Space plays, I and O set the start and end at the playhead, arrow keys step ${m.isVideo ? 'a frame' : 'a little'} (Shift for a second).`);

    m.button('<span class="ico">&#xE768;</span> Play selection', 'Play only the part you keep', () => m.playRange(r.start, r.end));
    document.addEventListener('keydown', (e) => {
      if (ui.typing(e) || e.ctrlKey || e.altKey || e.metaKey) return;
      if (e.key === 'i' || e.key === 'I') { e.preventDefault(); setIn(); }
      if (e.key === 'o' || e.key === 'O') { e.preventDefault(); setOut(); }
    });

    function sync() {
      sIn.set(r.start);
      eIn.set(r.end);
      $('b', keep).textContent = ui.tc(r.end - r.start);
      $('span', keep).textContent = `of ${ui.tc(d)}`;
      ui.status(`${ui.tc(r.start)} to ${ui.tc(r.end)}`);
      ui.check();
    }
    sync();

    const r3 = (v) => Math.round(v * 1000) / 1000;
    const whole = () => r.start < 0.005 && r.end > d - 0.005;
    return {
      params: () => ({ tool: 'trim', start: r3(r.start), end: r.end > d - 0.005 ? null : r3(r.end), trim_silence: !!(silence && silence.checked) }),
      valid: () => r.end - r.start < MIN ? 'The part to keep is too short'
        : !whole() || (silence && silence.checked) || 'Drag the handles to choose what to keep',
    };
  },
};
