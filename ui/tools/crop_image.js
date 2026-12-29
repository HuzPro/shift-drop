Editors.crop_image = {
  async mount(ctx) {
    const file = ctx.files[0];
    const [prevPath, dims] = await Promise.all([sd.call('image_preview', file.path, 1800), sd.call('image_dimensions', file.path)]);
    const img = new Image();
    img.src = ctx.url(prevPath);
    await img.decode();

    let rotate = 0, flipH = false, flipV = false;
    let W = dims[0], H = dims[1];
    let rect = { x: 0, y: 0, w: W, h: H };
    let aspect = null;

    const wrap = document.createElement('div');
    wrap.className = 'canvas-wrap';
    const cv = document.createElement('canvas');
    const ov = document.createElement('div');
    ov.className = 'overlay';
    const box = document.createElement('div');
    box.className = 'crop';
    ov.append(box);
    wrap.append(cv, ov);
    ctx.stage.append(wrap);
    const handles = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'].map((d) => {
      const h = document.createElement('div');
      h.className = 'handle';
      h.dataset.d = d;
      h.style.cursor = d + '-resize';
      box.append(h);
      return h;
    });

    function draw() {
      const rot = rotate % 180 !== 0;
      const sw = rot ? img.height : img.width, sh = rot ? img.width : img.height;
      const st = ctx.stage.getBoundingClientRect();
      const k = Math.min((st.width - 48) / sw, (st.height - 48) / sh, 1.5);
      cv.width = Math.round(sw * devicePixelRatio * k);
      cv.height = Math.round(sh * devicePixelRatio * k);
      cv.style.width = sw * k + 'px';
      cv.style.height = sh * k + 'px';
      const c = cv.getContext('2d');
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.translate(cv.width / 2, cv.height / 2);
      c.scale(flipH ? -1 : 1, flipV ? -1 : 1);
      c.rotate(rotate * Math.PI / 180);
      const dw = img.width * devicePixelRatio * k, dh = img.height * devicePixelRatio * k;
      c.drawImage(img, -dw / 2, -dh / 2, dw, dh);
      place();
    }
    // source pixels -> CSS pixels on the canvas
    const scale = () => parseFloat(cv.style.width) / W;
    function place() {
      const s = scale();
      Object.assign(box.style, { left: rect.x * s + 'px', top: rect.y * s + 'px', width: rect.w * s + 'px', height: rect.h * s + 'px' });
      const pos = { nw: [0, 0], n: [.5, 0], ne: [1, 0], e: [1, .5], se: [1, 1], s: [.5, 1], sw: [0, 1], w: [0, .5] };
      handles.forEach((h) => { const [a, b] = pos[h.dataset.d]; h.style.left = a * 100 + '%'; h.style.top = b * 100 + '%'; });
      wInput.value = Math.round(rect.w);
      hInput.value = Math.round(rect.h);
      ui.status(`${Math.round(rect.w)} × ${Math.round(rect.h)} px`);
    }
    function clamp() {
      rect.w = Math.max(8, Math.min(rect.w, W));
      rect.h = Math.max(8, Math.min(rect.h, H));
      rect.x = Math.max(0, Math.min(rect.x, W - rect.w));
      rect.y = Math.max(0, Math.min(rect.y, H - rect.h));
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
    ov.addEventListener('pointerdown', (e) => {
      const d = e.target.dataset.d || (e.target === box ? 'move' : null);
      if (!d) return;
      drag = { d, x: e.clientX, y: e.clientY, r: { ...rect } };
      ov.setPointerCapture(e.pointerId);
    });
    ov.addEventListener('pointermove', (e) => {
      if (!drag) return;
      const s = scale(), dx = (e.clientX - drag.x) / s, dy = (e.clientY - drag.y) / s, r = { ...drag.r };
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
        if (r.w < 8) { r.w = 8; }
        if (r.h < 8) { r.h = 8; }
      }
      rect = r;
      clamp();
      place();
    });
    ov.addEventListener('pointerup', () => drag = null);
    ov.addEventListener('pointercancel', () => drag = null);

    const ratios = [['free', 'Free'], ['orig', 'Original'], ['1', '1:1'], ['1.3333', '4:3'], ['1.5', '3:2'], ['1.7778', '16:9'], ['0.5625', '9:16']];
    const aspectChoice = ui.choice('Aspect ratio', ratios, 'free', (v) => {
      aspect = v === 'free' ? null : v === 'orig' ? W / H : +v;
      if (aspect) { rect = { x: 0, y: 0, w: W, h: H }; applyAspect(); }
      place();
    });
    const sizeField = ui.field('Size in pixels', '<div class="pair"><input type="number" min="8" placeholder="Width"><input type="number" min="8" placeholder="Height"></div>');
    const [wInput, hInput] = sizeField.querySelectorAll('input');
    wInput.onchange = () => { rect.w = +wInput.value || rect.w; if (aspect) rect.h = rect.w / aspect; clamp(); place(); };
    hInput.onchange = () => { rect.h = +hInput.value || rect.h; if (aspect) rect.w = rect.h * aspect; clamp(); place(); };

    const turn = (deg) => {
      rotate = (rotate + deg + 360) % 360;
      [W, H] = [H, W];
      rect = { x: 0, y: 0, w: W, h: H };
      applyAspect();
      draw();
    };
    ui.tool('&#xE7AD;', 'Rotate left', () => turn(-90));
    ui.tool('&#xE7AD;', 'Rotate right', () => turn(90)).style.transform = 'scaleX(-1)';
    ui.tool('&#xE8AB;', 'Flip horizontally', () => { flipH = !flipH; draw(); });
    ui.tool('&#xE8AB;', 'Flip vertically', () => { flipV = !flipV; draw(); }).style.transform = 'rotate(90deg)';
    ui.tool('&#xE777;', 'Reset', () => { rotate = 0; flipH = flipV = false; aspect = null; aspectChoice.set('free'); [W, H] = dims; rect = { x: 0, y: 0, w: W, h: H }; draw(); });

    new ResizeObserver(draw).observe(ctx.stage);
    draw();

    return {
      params: () => ({
        tool: 'crop_image',
        rect: (rect.x === 0 && rect.y === 0 && Math.round(rect.w) === W && Math.round(rect.h) === H) ? null
          : { x: Math.round(rect.x), y: Math.round(rect.y), w: Math.round(rect.w), h: Math.round(rect.h) },
        rotate, flip_h: flipH, flip_v: flipV,
      }),
    };
  },
};
