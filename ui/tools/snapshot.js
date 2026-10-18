Editors.snapshot = {
  applyLabel: 'Save frames',
  async mount(ctx) {
    const m = await ui.media(ctx, { markers: 'show' });
    if (!m.isVideo) throw new Error('This file has no picture to take frames from');
    const file = ctx.files[0];
    const frames = [];

    ui.heading('Frames');
    const strip = ui.el('div', 'frames');
    strip.style.setProperty('--ar', `${m.info.width} / ${m.info.height}`);
    ctx.panel.append(strip);
    const empty = ui.note('Scrub to a moment and press Add frame (F).');
    const every = ui.toggle('Also a frame every few seconds', false);
    const gap = ui.range('Every', 1, 60, Math.max(1, Math.min(60, Math.round(m.dur / 10))), 1, (v) => `${v} s`);
    const count = ui.note('');
    gap.closest('.field').hidden = true;
    count.hidden = true;
    every.addEventListener('change', () => { gap.closest('.field').hidden = count.hidden = !every.checked; sync(); });
    gap.addEventListener('input', sync);
    ui.note('Frames are saved as PNG images beside the video.');

    function thumb(f) {
      const cell = ui.el('div', 'frame', '<div class="pic"></div><span></span><button class="icon" title="Remove">&#xE711;</button>');
      $('span', cell).textContent = ui.tc(f.t);
      const pic = $('.pic', cell);
      if (m.canPlay && m.media.videoWidth) {
        const c = ui.el('canvas');
        c.width = 240;
        c.height = Math.round(240 * m.info.height / m.info.width);
        const grab = () => { try { c.getContext('2d').drawImage(m.media, 0, 0, c.width, c.height); pic.append(c); } catch { pic.classList.add('blank'); } };
        if (m.media.seeking) m.media.addEventListener('seeked', grab, { once: true }); else grab();
      } else {
        sd.call('media_frame', file.path, f.t, 240).then((p) => {
          const u = ui.url(p);
          if (!u) throw new Error();
          const im = new Image();
          im.src = u;
          pic.append(im);
        }).catch(() => pic.classList.add('blank'));
      }
      pic.onclick = () => { m.pause(); m.seek(f.t); };
      $('button', cell).onclick = () => { frames.splice(frames.indexOf(f), 1); cell.remove(); sync(); };
      return cell;
    }
    function add() {
      const t = Math.round(m.t * 1000) / 1000;
      if (frames.some((f) => Math.abs(f.t - t) < m.step / 2)) { ui.status('That frame is already in the list'); return; }
      m.pause();
      const f = { t };
      frames.push(f);
      frames.sort((a, b) => a.t - b.t);
      const cell = thumb(f);
      strip.insertBefore(cell, strip.children[frames.indexOf(f)] || null);
      cell.classList.add('rise');
      sync();
    }
    m.button('<span class="ico">&#xE710;</span> Add frame', 'Add the frame at the playhead (F)', add, 'primary');
    document.addEventListener('keydown', (e) => {
      if (ui.typing(e) || e.ctrlKey || e.altKey || e.metaKey) return;
      if (e.key === 'f' || e.key === 'F') { e.preventDefault(); add(); }
    });

    function sync() {
      m.tl.markers = frames.map((f) => f.t);
      m.tl.render();
      empty.hidden = frames.length > 0;
      const n = every.checked ? Math.floor(m.dur / +gap.value) + 1 : 0;
      count.textContent = `About ${n} ${n === 1 ? 'frame' : 'frames'} from the whole video.`;
      const total = frames.length + n;
      ui.status(total ? `${total} ${total === 1 ? 'frame' : 'frames'} to save` : '');
      ui.check();
    }
    sync();

    return {
      params: () => ({ tool: 'snapshot', times: frames.map((f) => f.t), every: every.checked ? +gap.value : 0 }),
      valid: () => frames.length > 0 || every.checked || 'Add a frame, or turn on a frame every few seconds',
    };
  },
};
