Editors.split_video = {
  applyLabel: 'Save clips',
  async mount(ctx) {
    const m = await ui.media(ctx, { markers: 'edit', onChange: () => sync(), onSelect: () => sync() });
    const d = m.dur, tl = m.tl, MAX = Math.max(2, Math.min(50, Math.floor(d / 0.5)));
    let mode = 'at', parts = Math.min(2, MAX), mine = [];

    ui.seg('Split', [['at', 'At points'], ['equal', 'Equal parts']], mode, (v) => {
      mode = v;
      if (v === 'equal') mine = [...tl.markers]; else tl.markers = mine;
      tl.frozen = v === 'equal';
      tl.msel = -1;
      partsIn.closest('.field').hidden = v !== 'equal';
      help.hidden = v === 'equal';
      sync();
    });
    const partsIn = ui.range('Parts', 2, MAX, parts, 1, (v) => `${v} clips`);
    partsIn.closest('.field').hidden = true;
    partsIn.addEventListener('input', () => { parts = +partsIn.value; sync(); });
    const clipsF = ui.field('Clips', '<div class="list clips"></div>');
    const clips = $('.clips', clipsF);
    const help = ui.note('Click the timeline to add a split point, drag one to move it, double-click it or press Delete to remove it.');

    const splitHere = () => { if (mode === 'at' && !tl.addMarker(m.t)) ui.status('Too close to another split point or an end'); };
    m.button('<span class="ico">&#xE8C6;</span> Split here', 'Add a split point at the playhead (S)', splitHere);
    document.addEventListener('keydown', (e) => {
      if (ui.typing(e) || e.ctrlKey || e.altKey || e.metaKey) return;
      if (e.key === 's' || e.key === 'S') { e.preventDefault(); splitHere(); }
    });
    tl.el.addEventListener('dblclick', (e) => {
      const mk = e.target.closest('.mk');
      if (!mk || mode !== 'at') return;
      tl.markers.splice(+mk.dataset.m, 1);
      tl.msel = -1;
      tl.render();
      sync();
    });

    const points = () => mode === 'equal' ? Array.from({ length: parts - 1 }, (_, i) => d * (i + 1) / parts) : [...tl.markers].sort((a, b) => a - b);
    function sync() {
      if (mode === 'equal') { tl.markers = points(); tl.render(); }
      const p = points(), edges = [0, ...p, d];
      clips.replaceChildren(...edges.slice(1).map((end, i) => {
        const start = edges[i];
        const li = ui.el('div', 'li', `<span class="idx">${i + 1}</span><div class="grow"><b>${ui.secs(end - start)}</b><span>${ui.tc(start)} – ${ui.tc(end)}</span></div>`);
        li.onclick = () => { m.pause(); m.seek(start); };
        if (mode === 'at' && i < p.length) {
          const x = ui.el('button', 'icon', '&#xE711;');
          x.title = 'Remove the split after this clip';
          x.onclick = (e) => {
            e.stopPropagation();
            tl.markers.splice(tl.markers.indexOf(p[i]), 1);
            tl.msel = -1;
            tl.render();
            sync();
          };
          li.append(x);
        }
        return li;
      }));
      ui.status(p.length ? `${p.length + 1} clips` : '');
      ui.check();
    }
    sync();

    const r3 = (v) => Math.round(v * 1000) / 1000;
    return {
      params: () => mode === 'equal' ? { tool: 'split', mode: 'equal', parts } : { tool: 'split', mode: 'at', points: points().map(r3) },
      valid() {
        const p = points();
        if (!p.length) return 'Click the timeline where the video should be split';
        const edges = [0, ...p, d];
        if (edges.some((e, i) => i && e - edges[i - 1] < 0.1)) return 'Two split points are too close together';
        return true;
      },
    };
  },
};
