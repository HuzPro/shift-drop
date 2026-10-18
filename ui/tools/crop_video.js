Editors.crop_video = {
  async mount(ctx) {
    const m = await ui.media(ctx, {});
    if (!m.isVideo) throw new Error('This file has no picture to crop');
    const W = m.info.width, H = m.info.height, MIN = 16;
    let rect = { x: 0, y: 0, w: W, h: H }, aspect = null;

    const box = ui.el('div', 'crop');
    m.overlay.append(box);
    const handles = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'].map((d) => {
      const h = ui.el('div', 'handle');
      h.dataset.d = d;
      h.style.cursor = d + '-resize';
      box.append(h);
      return h;
    });
    const POS = { nw: [0, 0], n: [.5, 0], ne: [1, 0], e: [1, .5], se: [1, 1], s: [.5, 1], sw: [0, 1], w: [0, .5] };
    handles.forEach((h) => { const [a, b] = POS[h.dataset.d]; h.style.left = a * 100 + '%'; h.style.top = b * 100 + '%'; });

    // even numbers keep every encoder happy
    const even = (v) => Math.round(v / 2) * 2;
    const out = () => {
      const w = Math.max(MIN, Math.min(even(rect.w), W - (W % 2))), h = Math.max(MIN, Math.min(even(rect.h), H - (H % 2)));
      const x = ui.clamp(even(rect.x), 0, Math.max(0, W - w)), y = ui.clamp(even(rect.y), 0, Math.max(0, H - h));
      return { x: x - (x % 2), y: y - (y % 2), w, h };
    };
    function place() {
      const s = m.k();
      Object.assign(box.style, { left: rect.x * s + 'px', top: rect.y * s + 'px', width: rect.w * s + 'px', height: rect.h * s + 'px' });
      const o = out();
      wIn.value = o.w;
      hIn.value = o.h;
      ui.status(`${o.w} × ${o.h} px`);
      ui.check();
    }
    function clamp() {
      rect.w = ui.clamp(rect.w, MIN, W);
      rect.h = ui.clamp(rect.h, MIN, H);
      rect.x = ui.clamp(rect.x, 0, W - rect.w);
      rect.y = ui.clamp(rect.y, 0, H - rect.h);
    }
    function applyAspect() {
      if (!aspect) return;
      const cx = rect.x + rect.w / 2, cy = rect.y + rect.h / 2;
      let w = rect.w, h = w / aspect;
      if (h > H) { h = H; w = h * aspect; }
      if (w > W) { w = W; h = w / aspect; }
      rect = { x: cx - w / 2, y: cy - h / 2, w, h };
      clamp();
    }

    let drag = null;
    m.overlay.addEventListener('pointerdown', (e) => {
      const d = e.target.dataset.d || (e.target === box ? 'move' : null);
      if (!d || e.button !== 0) return;
      m.pause();
      drag = { d, x: e.clientX, y: e.clientY, r: { ...rect } };
      m.overlay.setPointerCapture(e.pointerId);
      e.preventDefault();
    });
    m.overlay.addEventListener('pointermove', (e) => {
      if (!drag) return;
      const s = m.k(), dx = (e.clientX - drag.x) / s, dy = (e.clientY - drag.y) / s, r = { ...drag.r };
      if (drag.d === 'move') { r.x += dx; r.y += dy; }
      else {
        if (drag.d.includes('w')) { r.x += dx; r.w -= dx; }
        if (drag.d.includes('e')) r.w += dx;
        if (drag.d.includes('n')) { r.y += dy; r.h -= dy; }
        if (drag.d.includes('s')) r.h += dy;
        if (aspect) {
          if (drag.d === 'n' || drag.d === 's') r.w = r.h * aspect; else r.h = r.w / aspect;
          if (drag.d.includes('n')) r.y = drag.r.y + drag.r.h - r.h;
          if (drag.d.includes('w')) r.x = drag.r.x + drag.r.w - r.w;
        }
        r.w = Math.max(MIN, r.w);
        r.h = Math.max(MIN, r.h);
      }
      rect = r;
      clamp();
      place();
    });
    const up = () => { drag = null; };
    m.overlay.addEventListener('pointerup', up);
    m.overlay.addEventListener('pointercancel', up);

    const ratios = [['free', 'Free'], ['orig', 'Original'], ['1', '1:1'], ['0.8', '4:5'], ['1.3333', '4:3'], ['1.7778', '16:9'], ['0.5625', '9:16']];
    ui.choice('Aspect ratio', ratios, 'free', (v) => {
      aspect = v === 'free' ? null : v === 'orig' ? W / H : +v;
      if (aspect) { rect = { x: 0, y: 0, w: W, h: H }; applyAspect(); }
      place();
    });
    const sizeField = ui.field('Size in pixels', `<div class="pair"><input type="number" min="${MIN}" max="${W}" step="2" placeholder="Width"><input type="number" min="${MIN}" max="${H}" step="2" placeholder="Height"></div>`);
    const [wIn, hIn] = sizeField.querySelectorAll('input');
    wIn.onchange = () => { const v = ui.num(wIn); if (v) { rect.w = v; if (aspect) rect.h = rect.w / aspect; } clamp(); place(); };
    hIn.onchange = () => { const v = ui.num(hIn); if (v) { rect.h = v; if (aspect) rect.w = rect.h * aspect; } clamp(); place(); };
    ui.note(`The source is ${W} × ${H}. Sizes are rounded to even numbers for the encoder. Scrub the timeline to check the crop across the video.`);
    ui.tool('&#xE777;', 'Reset the crop', () => { rect = { x: 0, y: 0, w: W, h: H }; applyAspect(); place(); });

    m.onLayout.push(place);
    place();

    const full = () => { const o = out(); return o.x === 0 && o.y === 0 && o.w >= W - 1 && o.h >= H - 1; };
    return {
      params: () => ({ tool: 'crop_video', rect: out() }),
      valid: () => !full() || 'Drag the edges of the frame to crop',
    };
  },
};
