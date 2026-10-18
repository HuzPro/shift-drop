Editors.visualize = {
  applyLabel: 'Save video',
  async mount(ctx) {
    const file = ctx.files[0];
    const WAVE = ['#ffffff', '#ff8a3d', '#ffcc00', '#34c759', '#5ac8fa', '#0a84ff', '#af52de', '#ff375f'];
    const BACK = ['#141416', '#000000', '#16233f', '#2a1838', '#0e2a22', '#3a1f14', '#f2f2f7', '#ffffff'];
    const RATIO = { Landscape: 16 / 9, Portrait: 9 / 16, Square: 1 };
    const st = { still: false, aspect: 'Landscape' };
    let peaks = null;

    const cv = ui.el('canvas', 'viz');
    const tag = ui.el('span', 'vtag', '<span class="ico">&#xE714;</span> Video');
    const box = ui.el('div', 'canvas-wrap');
    box.append(cv, tag);
    ctx.stage.append(box);

    ui.seg('Make', [['video', 'Waveform video'], ['still', 'Still image']], 'video', (v) => { st.still = v === 'still'; $('#apply').textContent = st.still ? 'Save image' : 'Save video'; loop(); });
    ui.seg('Shape', [['Landscape', 'Landscape'], ['Portrait', 'Portrait'], ['Square', 'Square']], st.aspect, (v) => { st.aspect = v; place(); });
    const wave = ui.swatches('Wave colour', WAVE, WAVE[1], () => paint());
    const back = ui.swatches('Background', BACK, BACK[0], () => paint());
    const what = ui.note('');

    let t0 = performance.now(), raf = null;
    function paint(now = performance.now()) {
      const c = cv.getContext('2d'), W = cv.width, H = cv.height;
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.fillStyle = back.get();
      c.fillRect(0, 0, W, H);
      const p = peaks && peaks.length ? peaks : Array.from({ length: 120 }, (_, i) => 0.25 + 0.6 * Math.abs(Math.sin(i * 0.37) * Math.cos(i * 0.11)));
      const n = st.aspect === 'Portrait' ? 48 : st.aspect === 'Square' ? 64 : 96;
      const padX = W * 0.08, bw = (W - padX * 2) / n, mid = H / 2, amp = Math.min(H * 0.32, W * 0.3);
      const prog = st.still ? 1 : ((now - t0) / 8000) % 1;
      c.fillStyle = wave.get();
      for (let i = 0; i < n; i++) {
        let v = 0;
        for (let j = Math.floor(i * p.length / n); j < Math.max(Math.floor(i * p.length / n) + 1, Math.floor((i + 1) * p.length / n)); j++) v = Math.max(v, p[j] || 0);
        const hgt = Math.max(bw * 0.5, v * amp);
        c.globalAlpha = st.still || i / n <= prog ? 1 : 0.35;
        c.beginPath();
        c.roundRect(padX + i * bw + bw * 0.18, mid - hgt, bw * 0.64, hgt * 2, bw * 0.32);
        c.fill();
      }
      c.globalAlpha = 1;
    }
    function loop() {
      cancelAnimationFrame(raf);
      tag.hidden = st.still;
      what.textContent = st.still
        ? 'A single PNG of the whole track’s waveform.'
        : 'An MP4 with the waveform moving along as the audio plays.';
      if (st.still) { paint(); return; }
      const tick = (now) => { paint(now); raf = requestAnimationFrame(tick); };
      raf = requestAnimationFrame(tick);
    }
    function place() {
      const r = ctx.stage.getBoundingClientRect(), a = RATIO[st.aspect], dpr = devicePixelRatio || 1;
      const k = ui.fit(a * 1000, 1000, r.width - 64, r.height - 64, 1);
      cv.style.width = a * 1000 * k + 'px';
      cv.style.height = 1000 * k + 'px';
      cv.width = Math.round(a * 1000 * k * dpr);
      cv.height = Math.round(1000 * k * dpr);
      paint();
      ui.status(`${st.aspect} · ${st.still ? 'still image' : 'video'}`);
    }

    sd.call('media_waveform', file.path, 400).then((w) => { peaks = w; paint(); }).catch(() => {});
    new ResizeObserver(place).observe(ctx.stage);
    place();
    loop();

    return {
      params: () => ({ tool: 'visualize', still: st.still, aspect: st.aspect, color: wave.rgba(), background: back.rgba(), image: null }),
      valid: () => true,
    };
  },
};
