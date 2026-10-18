Editors.edit_image = {
  async mount(ctx) {
    const img = await ui.preview(ctx.files[0].path, 1600);
    const GROUPS = [
      ['Light', [['exposure', 'Exposure'], ['contrast', 'Contrast'], ['highlights', 'Highlights'], ['shadows', 'Shadows']]],
      ['Colour', [['saturation', 'Saturation'], ['vibrance', 'Vibrance'], ['temperature', 'Temperature'], ['tint', 'Tint']]],
      ['Detail', [['sharpness', 'Sharpness'], ['clarity', 'Clarity'], ['dehaze', 'Dehaze'], ['noise_reduction', 'Noise reduction', 0]]],
      ['Effects', [['vignette', 'Vignette'], ['grain', 'Grain', 0]]],
    ];
    const v = {};
    const sliders = {};

    const wrap = ui.el('div', 'canvas-wrap');
    const cv = ui.el('canvas');
    const badge = ui.el('div', 'badge glass', 'Original');
    wrap.append(cv, badge);
    ctx.stage.append(wrap);
    // canvas filters can't sharpen, so an SVG convolution does it
    const fx = ui.el('div', 'fx-defs', '<svg width="0" height="0" aria-hidden="true"><filter id="sd-sharp" color-interpolation-filters="sRGB"><feConvolveMatrix order="3" preserveAlpha="true" kernelMatrix="0 0 0 0 1 0 0 0 0"/></filter></svg>');
    document.body.append(fx);
    const kernel = $('feConvolveMatrix', fx);
    const noise = ui.el('canvas');
    noise.width = noise.height = 160;
    {
      const n = noise.getContext('2d'), d = n.createImageData(160, 160);
      for (let i = 0; i < d.data.length; i += 4) { const g = Math.random() * 255; d.data[i] = d.data[i + 1] = d.data[i + 2] = g; d.data[i + 3] = 255; }
      n.putImageData(d, 0, 0);
    }

    let orig = false, queued = false;
    function paint() {
      const c = cv.getContext('2d'), W = cv.width, H = cv.height, k = W / Math.max(1, parseFloat(cv.style.width) || W);
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.globalAlpha = 1;
      c.globalCompositeOperation = 'source-over';
      c.filter = 'none';
      c.clearRect(0, 0, W, H);
      badge.classList.toggle('on', orig);
      if (orig) { c.drawImage(img, 0, 0, W, H); return; }
      const sharp = Math.max(0, v.sharpness) / 100 * 1.2 + Math.max(0, v.clarity) / 100 * 0.4;
      const f = [
        `brightness(${Math.pow(2, v.exposure / 100 * 1.5).toFixed(3)})`,
        `contrast(${Math.max(0, 1 + v.contrast / 100 * 0.6 + v.clarity / 100 * 0.2 + v.dehaze / 100 * 0.3).toFixed(3)})`,
        `saturate(${Math.max(0, 1 + v.saturation / 100 + v.vibrance / 100 * 0.5 + v.dehaze / 100 * 0.15).toFixed(3)})`,
      ];
      const soft = Math.max(0, v.noise_reduction) / 100 * 1.4 + Math.max(0, -v.sharpness) / 100 * 1.6;
      if (soft > 0) f.push(`blur(${(soft * k).toFixed(2)}px)`);
      if (sharp > 0) {
        const a = sharp.toFixed(3);
        kernel.setAttribute('kernelMatrix', `0 -${a} 0 -${a} ${(1 + 4 * sharp).toFixed(3)} -${a} 0 -${a} 0`);
        f.push('url(#sd-sharp)');
      }
      c.filter = f.join(' ');
      c.drawImage(img, 0, 0, W, H);
      c.filter = 'none';
      const blend = (mode, alpha, draw) => {
        if (alpha <= 0) return;
        c.globalCompositeOperation = mode;
        c.globalAlpha = Math.min(1, alpha);
        draw();
        c.globalAlpha = 1;
        c.globalCompositeOperation = 'source-over';
      };
      const self = () => c.drawImage(cv, 0, 0);
      const fill = (col) => () => { c.fillStyle = col; c.fillRect(0, 0, W, H); };
      blend(v.shadows > 0 ? 'screen' : 'multiply', Math.abs(v.shadows) / 100 * 0.35, self);
      blend(v.highlights > 0 ? 'screen' : 'multiply', Math.abs(v.highlights) / 100 * 0.3, self);
      blend('soft-light', Math.abs(v.temperature) / 100 * 0.55, fill(v.temperature > 0 ? 'rgb(255,138,20)' : 'rgb(20,110,255)'));
      blend('soft-light', Math.abs(v.tint) / 100 * 0.45, fill(v.tint > 0 ? 'rgb(230,30,200)' : 'rgb(30,200,70)'));
      blend('screen', Math.max(0, -v.dehaze) / 100 * 0.3, fill('rgb(255,255,255)'));
      if (v.vignette) {
        const g = c.createRadialGradient(W / 2, H / 2, Math.min(W, H) * 0.3, W / 2, H / 2, Math.hypot(W, H) / 2);
        const col = v.vignette > 0 ? '0,0,0' : '255,255,255';
        g.addColorStop(0, `rgba(${col},0)`);
        g.addColorStop(1, `rgba(${col},${(Math.abs(v.vignette) / 100 * 0.75).toFixed(3)})`);
        c.fillStyle = g;
        c.fillRect(0, 0, W, H);
      }
      blend('overlay', v.grain / 100 * 0.45, () => { c.fillStyle = c.createPattern(noise, 'repeat'); c.fillRect(0, 0, W, H); });
    }
    const render = () => {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; paint(); });
    };
    function place() {
      const r = ctx.stage.getBoundingClientRect();
      const k = ui.fit(img.naturalWidth, img.naturalHeight, r.width - 48, r.height - 48, 1.5);
      const w = img.naturalWidth * k, h = img.naturalHeight * k, dpr = devicePixelRatio || 1;
      cv.style.width = w + 'px';
      cv.style.height = h + 'px';
      cv.width = Math.round(Math.min(img.naturalWidth, w * dpr));
      cv.height = Math.round(Math.min(img.naturalHeight, h * dpr));
      paint();
    }

    const fmt = (x) => x > 0 ? '+' + x : x < 0 ? '−' + -x : '0';
    for (const [group, items] of GROUPS) {
      ui.heading(group);
      for (const [key, label, min = -100] of items) {
        v[key] = 0;
        const r = ui.range(label, min, 100, 0, 1, fmt);
        r.classList.toggle('bi', min < 0);
        r.title = 'Double-click to reset';
        const paintTrack = () => {
          if (min >= 0) return;
          const p = (+r.value + 100) / 2;
          r.style.setProperty('--a', Math.min(50, p) + '%');
          r.style.setProperty('--b', Math.max(50, p) + '%');
        };
        r.addEventListener('input', () => { v[key] = +r.value; paintTrack(); render(); ui.check(); });
        r.addEventListener('dblclick', () => ui.setRange(r, 0));
        r.closest('.field').querySelector('label').addEventListener('dblclick', () => ui.setRange(r, 0));
        paintTrack();
        sliders[key] = r;
      }
    }
    const resetAll = () => { for (const k in sliders) if (v[k]) ui.setRange(sliders[k], 0); };
    const reset = ui.el('button', 'ghost wide', 'Reset all');
    reset.onclick = resetAll;
    ctx.panel.append(reset);

    const cmp = ui.tool(ui.icons.compare, 'Hold to compare with the original', () => {});
    const hold = (on) => { if (orig !== on) { orig = on; render(); } };
    cmp.addEventListener('pointerdown', () => hold(true));
    for (const t of ['pointerup', 'pointerleave', 'pointercancel', 'blur']) cmp.addEventListener(t, () => hold(false));
    cmp.addEventListener('keydown', (e) => { if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); hold(true); } });
    cmp.addEventListener('keyup', () => hold(false));
    ui.tool('&#xE777;', 'Reset all', resetAll);

    new ResizeObserver(place).observe(ctx.stage);
    ui.onTheme(render);
    place();
    ui.status('Double-click a slider to reset it');

    return {
      params: () => ({ tool: 'edit_image', ...Object.fromEntries(Object.entries(v).map(([k, x]) => [k, ui.clamp(Math.round(x), k === 'grain' || k === 'noise_reduction' ? 0 : -100, 100)])) }),
      valid: () => Object.values(v).some((x) => x !== 0) || 'Move a slider to change the photo',
    };
  },
};
