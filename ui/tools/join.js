Editors.join = {
  applyLabel: 'Join',
  async mount(ctx) {
    const audio = ctx.kind === 'Audio';
    const items = ctx.files.map((f) => ({ ...f, info: null, frame: null }));
    const q = ui.queue(3);

    const stage = ui.el('div', 'stage-fill', '<div class="list big"></div>');
    ctx.stage.append(stage);
    const list = $('.list', stage);

    const total = ui.field('Total length', '<div class="big"><b>…</b><span class="dim"></span></div>');
    const size = audio ? null : ui.field('Frame size', '<div class="big sm"><b>…</b></div>');
    ui.note(audio
      ? 'The files play one after another with no gap, in this order.'
      : 'The first clip sets the frame size. Clips with a different shape are scaled to fit, with black bars where needed.');
    ui.note('Drag to reorder, or focus a row and press Alt+Up or Alt+Down.');

    const detail = (it) => {
      const i = it.info;
      if (!i) return sd.fmtSize(it.size);
      return [ui.tc(i.duration, 1), !audio && i.width ? `${i.width} × ${i.height}` : '', sd.fmtSize(it.size)].filter(Boolean).join(' · ');
    };
    const paint = ui.orderList(list, items, {
      scroller: stage,
      onChange: () => summary(),
      render(it, li, i) {
        const pic = $('.pic', li);
        if (!pic.firstChild) pic.append(audio ? ui.el('span', 'ico badge', '&#xE8D6;') : ui.el('img', 'thumb wide'));
        if (!audio && it.frame) $('img', pic).src = it.frame;
        const first = items[0].info, mine = it.info;
        const odd = !audio && i > 0 && first && mine && mine.width && (mine.width * first.height !== mine.height * first.width);
        $('.grow span', li).innerHTML = ui.esc(detail(it)) + (i === 0 && !audio ? ' <span class="tag">Sets the frame size</span>' : odd ? ' <span class="tag dim">Scaled to fit</span>' : '');
      },
    });
    function summary() {
      const known = items.filter((it) => it.info);
      const secs = known.reduce((a, it) => a + (+it.info.duration || 0), 0);
      $('b', total).textContent = known.length ? ui.tc(secs, 1) : '—';
      $('span', total).textContent = `${items.length} ${audio ? 'files' : 'clips'}${known.length < items.length ? ', some lengths unknown' : ''}`;
      if (size) { const f = items[0].info; $('b', size).textContent = f && f.width ? `${f.width} × ${f.height}` : '—'; }
      ui.status(`${items.length} ${audio ? 'files' : 'clips'} in this order`);
      ui.check();
    }

    Promise.all(items.map((it) => q(async () => {
      try { it.info = await sd.call('media_probe', it.path); } catch { it.info = null; }
      if (audio || !it.info || !it.info.has_video) return;
      try {
        const u = ui.url(await sd.call('media_frame', it.path, Math.min(1, it.info.duration * 0.1), 240));
        if (u) it.frame = u;
      } catch { /* the row keeps its blank thumbnail */ }
    }).then(() => { paint(); summary(); }))).then(summary);
    summary();

    return {
      params: () => ({ tool: 'join', order: items.map((it) => it.path) }),
      valid: () => items.length >= 2 || 'Joining needs at least two files',
    };
  },
};
