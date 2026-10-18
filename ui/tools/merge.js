Editors.merge = {
  applyLabel: 'Merge',
  async mount(ctx) {
    const items = ctx.files.map((f) => ({ ...f, pages: null, thumb: null }));
    const q = ui.queue(3);

    const stage = ui.el('div', 'stage-fill', '<div class="list big"></div>');
    ctx.stage.append(stage);
    const list = $('.list', stage);

    const total = ui.field('Pages in the new PDF', '<div class="big"><b>…</b><span class="dim"></span></div>');
    ui.note('Pages are added file by file, in this order. Each file keeps its own page sizes.');
    ui.note('Drag to reorder, or focus a row and press Alt+Up or Alt+Down.');

    const pages = (n) => n == null ? 'Page count unknown' : n === 1 ? '1 page' : `${n} pages`;
    const paint = ui.orderList(list, items, {
      scroller: stage,
      onChange: () => summary(),
      render(it, li) {
        const pic = $('.pic', li);
        if (!pic.firstChild) pic.append(ui.el('img', 'thumb page'));
        if (it.thumb) $('img', pic).src = it.thumb;
        $('.grow span', li).textContent = `${pages(it.pages)} · ${sd.fmtSize(it.size)}`;
      },
    });
    function summary() {
      const known = items.filter((it) => it.pages != null);
      $('b', total).textContent = known.length ? known.reduce((a, it) => a + it.pages, 0) : '—';
      $('span', total).textContent = `from ${items.length} PDFs${known.length < items.length ? ', some counts unknown' : ''}`;
      ui.status(`${items.length} PDFs in this order`);
      ui.check();
    }

    Promise.all(items.map((it) => q(async () => {
      try { it.pages = await sd.call('pdf_page_count', it.path); } catch { it.pages = null; }
      try { const u = ui.url(await sd.call('pdf_render_page', it.path, 0, 200)); if (u) it.thumb = u; } catch { /* blank thumbnail */ }
    }).then(() => { paint(); summary(); }))).then(summary);
    summary();

    return {
      params: () => ({ tool: 'merge', order: items.map((it) => it.path) }),
      valid: () => items.length >= 2 || 'Merging needs at least two PDFs',
    };
  },
};
