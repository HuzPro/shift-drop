Editors.organize = {
  wide: true,
  async mount(ctx) {
    const file = ctx.files[0];
    const count = await sd.call('pdf_page_count', file.path);
    if (!(count > 0)) throw new Error('This PDF has no pages');
    // turn is the on-screen angle (keeps spinning forward so the animation never runs backwards)
    let pages = Array.from({ length: count }, (_, i) => ({ id: i, page: i, rotate: 0, turn: 0 }));
    let nextId = count, anchor = null, justDragged = false;
    const sel = new Set();
    const hist = [JSON.stringify(pages)];
    let hi = 0;
    const thumbs = new Map(), tiles = new Map(), q = ui.queue(3);

    const stage = ui.el('div', 'stage-fill');
    const grid = ui.el('div', 'pages');
    stage.append(grid);
    ctx.stage.append(stage);
    const io = new IntersectionObserver((es) => {
      for (const e of es) if (e.isIntersecting) { io.unobserve(e.target); load(e.target); }
    }, { root: stage, rootMargin: '600px' });

    function load(t) {
      const pg = t.entry.page;
      if (!thumbs.has(pg)) thumbs.set(pg, q(() => sd.call('pdf_render_page', file.path, pg, 320)).then((p) => ui.url(p)).catch(() => null));
      thumbs.get(pg).then((u) => {
        for (const x of tiles.values()) if (x.entry.page === pg) { if (u) $('img', x).src = u; else x.classList.add('blank'); }
      });
    }
    function tile(p) {
      let t = tiles.get(p.id);
      if (!t) {
        t = ui.el('div', 'tile', `<div class="paper"><img alt=""></div><div class="cap"><b></b><span></span></div>
          <div class="acts"><button class="icon" data-a="left" title="Rotate left">&#xE7AD;</button><button class="icon flip" data-a="right" title="Rotate right">&#xE7AD;</button><button class="icon" data-a="dup" title="Duplicate">&#xE8C8;</button><button class="icon" data-a="del" title="Delete">&#xE74D;</button></div>`);
        t.tabIndex = 0;
        tiles.set(p.id, t);
        t.entry = p;
        io.observe(t);
      }
      t.entry = p;
      return t;
    }
    function render() {
      grid.replaceChildren(...pages.map((p, i) => {
        const t = tile(p);
        $('b', t).textContent = i + 1;
        $('.cap span', t).textContent = p.page !== i ? `was ${p.page + 1}` : '';
        $('img', t).style.transform = `rotate(${p.turn}deg)`;
        t.classList.toggle('on', sel.has(p.id));
        return t;
      }));
      for (const b of [rotL, rotR, dupB, delB]) b.disabled = !sel.size;
      undoB.disabled = hi <= 0;
      redoB.disabled = hi >= hist.length - 1;
      ui.status(`${pages.length} ${pages.length === 1 ? 'page' : 'pages'}${sel.size ? ` · ${sel.size} selected` : ' · click to select, Ctrl or Shift for several, drag to reorder'}`);
      ui.check();
    }
    function commit() {
      hist.length = hi + 1;
      hist.push(JSON.stringify(pages));
      hi++;
      if (hist.length > 100) { hist.shift(); hi--; }
    }
    const restore = (i) => {
      hi = i;
      pages = JSON.parse(hist[hi]);
      for (const id of [...sel]) if (!pages.some((p) => p.id === id)) sel.delete(id);
      render();
    };

    const ids = (id) => id != null && !sel.has(id) ? [id] : [...sel];
    function act(a, list) {
      if (!list.length) return;
      if (a === 'left' || a === 'right') {
        const d = a === 'left' ? -90 : 90;
        for (const p of pages) if (list.includes(p.id)) { p.turn += d; p.rotate = ((p.turn % 360) + 360) % 360; }
      } else if (a === 'dup') {
        const out = [];
        for (const p of pages) {
          out.push(p);
          if (list.includes(p.id)) out.push({ ...p, id: nextId++ });
        }
        pages = out;
      } else if (a === 'del') {
        if (pages.length - list.length < 1) { ui.status('A PDF needs at least one page'); return; }
        pages = pages.filter((p) => !list.includes(p.id));
        list.forEach((id) => sel.delete(id));
      }
      commit();
      render();
    }

    grid.addEventListener('click', (e) => {
      if (justDragged) return;
      const t = e.target.closest('.tile'), b = e.target.closest('button[data-a]');
      if (b && t) { act(b.dataset.a, ids(t.entry.id)); return; }
      if (!t) return;
      const id = t.entry.id, order = pages.map((p) => p.id);
      if (e.shiftKey && anchor != null && order.includes(anchor)) {
        const [a, z] = [order.indexOf(anchor), order.indexOf(id)].sort((x, y) => x - y);
        if (!e.ctrlKey) sel.clear();
        order.slice(a, z + 1).forEach((x) => sel.add(x));
      } else if (e.ctrlKey || e.metaKey) {
        sel.has(id) ? sel.delete(id) : sel.add(id);
        anchor = id;
      } else {
        sel.clear();
        sel.add(id);
        anchor = id;
      }
      render();
    });
    stage.addEventListener('click', (e) => { if ((e.target === stage || e.target === grid) && sel.size) { sel.clear(); render(); } });
    grid.addEventListener('dblclick', (e) => { const t = e.target.closest('.tile'); if (t && !e.target.closest('button')) act('right', [t.entry.id]); });

    ui.sortable(grid, (el) => {
      justDragged = true;
      setTimeout(() => { justDragged = false; }, 0);
      const moved = el.entry.id, order = [...grid.children].map((c) => c.entry);
      if (sel.has(moved) && sel.size > 1) {
        const group = pages.filter((p) => sel.has(p.id)), rest = order.filter((p) => !sel.has(p.id));
        const at = order.slice(0, order.findIndex((p) => p.id === moved)).filter((p) => !sel.has(p.id)).length;
        pages = [...rest.slice(0, at), ...group, ...rest.slice(at)];
      } else pages = order;
      commit();
      render();
    }, { grid: true, scroller: stage });

    const rotL = ui.tool('&#xE7AD;', 'Rotate left (Shift+R)', () => act('left', [...sel]));
    const rotR = ui.tool('&#xE7AD;', 'Rotate right (R)', () => act('right', [...sel]));
    rotR.style.transform = 'scaleX(-1)';
    const dupB = ui.tool('&#xE8C8;', 'Duplicate (Ctrl+D)', () => act('dup', [...sel]));
    const delB = ui.tool('&#xE74D;', 'Delete (Delete)', () => act('del', [...sel]));
    ui.sep();
    const undoB = ui.tool('&#xE7A7;', 'Undo (Ctrl+Z)', () => { if (hi > 0) restore(hi - 1); });
    const redoB = ui.tool('&#xE7A6;', 'Redo (Ctrl+Y)', () => { if (hi < hist.length - 1) restore(hi + 1); });
    ui.tool('&#xE8B3;', 'Select all (Ctrl+A)', () => { pages.forEach((p) => sel.add(p.id)); render(); });

    window.addEventListener('keydown', (e) => {
      if (ui.typing(e)) return;
      const k = e.key.toLowerCase();
      if (e.key === 'Escape' && sel.size) { e.preventDefault(); e.stopPropagation(); sel.clear(); render(); return; }
      if (e.ctrlKey && k === 'a') { e.preventDefault(); pages.forEach((p) => sel.add(p.id)); render(); return; }
      if (e.ctrlKey && k === 'd') { e.preventDefault(); act('dup', [...sel]); return; }
      if (e.ctrlKey && (k === 'y' || (k === 'z' && e.shiftKey))) { e.preventDefault(); if (hi < hist.length - 1) restore(hi + 1); return; }
      if (e.ctrlKey && k === 'z') { e.preventDefault(); if (hi > 0) restore(hi - 1); return; }
      if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); act('del', [...sel]); return; }
      if (k === 'r' && !e.ctrlKey && !e.altKey) { e.preventDefault(); act(e.shiftKey ? 'left' : 'right', [...sel]); }
    }, true);

    render();

    return {
      params: () => ({ tool: 'organize', pages: pages.map((p) => ({ page: p.page, rotate: p.rotate })) }),
      valid() {
        if (!pages.length) return 'Keep at least one page';
        const same = pages.length === count && pages.every((p, i) => p.page === i && p.rotate === 0);
        return !same || 'Drag, rotate or delete pages to change the PDF';
      },
    };
  },
};
