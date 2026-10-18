Editors.compress_media = {
  async mount(ctx) {
    const files = ctx.files, many = files.length > 1, f0 = files[0];
    const audio = ctx.kind === 'Audio', gif = ctx.kind === 'Gif';
    const LEVELS = audio
      ? { Light: 'Near-original sound, modest savings', Medium: 'Clear sound, good for sharing', Strong: 'Smallest files, fine for speech' }
      : { Light: 'Looks the same, modest savings', Medium: 'Good balance for sharing', Strong: 'Smallest files, some detail lost' };
    // ponytail: rough output/input ratios per level; the real size depends on the content
    const RATIO = { Light: 0.7, Medium: 0.45, Strong: 0.25 };
    const HEIGHTS = [2160, 1440, 1080, 720, 480];
    let maxH = null;

    const probes = await Promise.all(files.map((f) => sd.call('media_probe', f.path).catch(() => null)));
    const p0 = probes[0];
    const stage = ui.el('div', many ? 'stage-fill' : 'cmp');
    ctx.stage.append(stage);
    let est = null, sub = null;
    const describe = (p, f) => [p ? ui.tc(p.duration, 1) : '', p && p.has_video && p.height ? `${p.width} × ${p.height}` : '', sd.fmtSize(f.size)].filter(Boolean).join(' · ');

    if (!many) {
      const view = ui.el('div', 'mediabox');
      stage.append(view);
      if (!p0) ui.empty(view, "Couldn't read this file's details", 'You can still compress it with a level.');
      else if (p0.has_video && !audio) {
        const im = new Image();
        im.className = 'shot';
        try {
          const u = gif ? ui.url(f0.path) : ui.url(await sd.call('media_frame', f0.path, p0.duration * 0.3, 1280));
          if (!u) throw new Error();
          im.src = u;
          await im.decode();
          view.append(im);
          const place = () => {
            const r = ctx.stage.getBoundingClientRect();
            const k = ui.fit(p0.width || im.naturalWidth, p0.height || im.naturalHeight, r.width - 48, r.height - 150, 1);
            im.style.width = Math.round((p0.width || im.naturalWidth) * k) + 'px';
            im.style.height = Math.round((p0.height || im.naturalHeight) * k) + 'px';
          };
          new ResizeObserver(place).observe(ctx.stage);
          place();
        } catch { ui.empty(view, 'No preview for this file', 'You can still compress it.'); }
      } else {
        const tl = ui.timeline(p0.duration);
        tl.el.classList.add('static');
        view.classList.add('wave');
        view.append(tl.el, tl.ticks);
        sd.call('media_waveform', f0.path, 900).then((w) => tl.wave(w)).catch(() => tl.wave([]));
      }
      const pills = ui.el('div', 'pills static', `<div class="pill glass"><small>Original</small><b>${sd.fmtSize(f0.size)}</b><span></span></div>
        <div class="pill glass good"><small>Saved copy</small><b class="e"></b><span class="a"></span></div>`);
      $('span', pills).textContent = describe(p0, f0).split(' · ').slice(0, -1).join(' · ') || ctx.kind;
      est = $('.e', pills);
      sub = $('.a', pills);
      stage.append(pills);
    } else {
      const total = files.reduce((a, f) => a + f.size, 0);
      stage.innerHTML = `<div class="list big"><div class="sum"><b>${files.length} files</b><span class="dim">${sd.fmtSize(total)} in total</span><span class="spacer"></span><b class="e"></b></div></div>`;
      est = $('.e', stage);
      files.forEach((f, i) => {
        const li = ui.el('div', 'li', `<span class="ico badge">${audio ? '&#xE8D6;' : '&#xE714;'}</span><div class="grow"><b></b><span>${describe(probes[i], f)}</span></div><span class="out dim"></span>`);
        $('b', li).textContent = f.name;
        stage.firstElementChild.append(li);
      });
    }

    const sq = ui.squeeze({ modes: ['level', 'percent', 'target_kb'], level: ctx.prefs.compress_level || 'Medium', size: f0.size, units: ['MB'], levels: LEVELS, onChange: () => update() });
    if (!audio) {
      const ch = ui.choice('Maximum height', [['orig', 'Original'], ...HEIGHTS.map((h) => [String(h), h + 'p'])], 'orig', (v) => { maxH = v === 'orig' ? null : +v; update(); });
      if (p0 && !many && p0.height) ch.el.querySelectorAll('button').forEach((b) => { if (+b.dataset.v >= p0.height) { b.disabled = true; b.title = 'The video is already this small'; } });
    }
    const warn = ui.note('');
    warn.classList.add('warn');
    ui.note(many ? 'Each file gets the same settings. Target sizes apply to each file.' : 'Target sizes are hit exactly by adjusting the bitrate.');

    // Estimated output bytes for one file, and whether it's exact.
    const guess = (f, p) => {
      const s = sq.get();
      if (!s) return null;
      if (s.mode === 'target_kb') return [Math.min(f.size, s.kb * 1024), true];
      if (s.mode === 'percent') return [f.size * s.percent / 100, false];
      let r = RATIO[s.level];
      if (maxH && p && p.height > maxH) r *= Math.pow(maxH / p.height, 1.6);
      return [f.size * r, false];
    };
    const update = () => {
      const s = sq.get();
      warn.hidden = true;
      if (!many) {
        const g = guess(f0, p0);
        est.textContent = g ? (g[1] ? 'up to ' : 'about ') + sd.fmtSize(Math.round(g[0])) : '—';
        const pct = g ? Math.round((1 - g[0] / f0.size) * 100) : 0;
        sub.textContent = g ? [pct > 0 ? `${pct}% smaller` : 'about the same', maxH && p0 && p0.height > maxH ? maxH + 'p' : ''].filter(Boolean).join(' · ') : '';
        if (s && s.mode === 'target_kb' && p0 && p0.duration > 0) {
          const kbps = s.kb * 8 * 1.024 / p0.duration;
          const low = audio ? kbps < 32 : kbps < 180;
          warn.hidden = !low;
          warn.textContent = audio ? 'That leaves very little for this length, so the sound will be muffled.' : 'That leaves very little for this length, so the video will look blocky.';
        }
      } else {
        let before = 0, after = 0;
        stage.querySelectorAll('.li .out').forEach((o, i) => {
          const g = guess(files[i], probes[i]);
          o.textContent = g ? ui.saving(files[i].size, g[0], !g[1]) : '';
          if (g) { before += files[i].size; after += g[0]; }
        });
        est.textContent = before ? `about ${Math.max(0, Math.round((1 - after / before) * 100))}% smaller` : '';
      }
      ui.check();
    };
    update();

    return {
      params: () => ({ tool: 'compress', squeeze: sq.get(), max_side: audio ? null : maxH, format: null }),
      valid() {
        const s = sq.get();
        if (!s) return 'Enter a target size above 0';
        if (!many && s.mode === 'target_kb' && s.kb * 1024 >= f0.size) return `Pick a target smaller than the file (${sd.fmtSize(f0.size)})`;
        return true;
      },
    };
  },
};
