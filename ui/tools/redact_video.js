Editors.redact_video = {
  async mount(ctx) {
    const m = await ui.media(ctx, { ranges: 'one', onChange: () => fromTimeline() });
    if (!m.isVideo) throw new Error('This file has no picture to redact');
    const W = m.info.width, H = m.info.height, d = m.dur;
    const COLORS = ['#000000', '#ffffff', '#8e8e93', '#ff3b30', '#ffcc00', '#34c759', '#0a84ff', '#af52de'];
    const r3 = (v) => Math.round(v * 1000) / 1000;
    let cover = 'blur';

    m.overlay.classList.add('draw');
    const bx = ui.boxes(m.overlay, {
      size: () => [W, H],
      k: m.k,
      look: () => ({ cover, color: colour.get() }),
      extra: () => ({ start: r3(m.t), end: null }),
      onChange: () => { rows(); ui.check(); },
      onSelect: () => { toTimeline(); rows(); },
    });
    bx.visible = (b) => m.t >= b.start - 1e-6 && m.t <= (b.end ?? d) + 1e-6;
    m.onTime.push(() => bx.layout());
    m.onLayout.push(() => bx.layout());
    m.overlay.addEventListener('pointerdown', () => m.pause(), true);

    ui.seg('Cover with', [['solid', 'Solid colour'], ['blur', 'Blur'], ['pixelate', 'Pixelate']], cover, (v) => { cover = v; colour.el.hidden = v !== 'solid'; bx.layout(); });
    const colour = ui.swatches('Colour', COLORS, COLORS[0], () => bx.layout());
    colour.el.hidden = true;

    ui.heading('Selected box');
    const sIn = ui.tcField('Shows from', (t) => setTimes(t, undefined));
    const eIn = ui.tcField('Until', (t) => setTimes(undefined, t >= d - 0.01 ? null : t));
    const times = ui.pair(sIn.el, eIn.el);
    const quick = ui.field('', '<div class="pair"><button>From the start</button><button>To the end</button></div>');
    const [fromB, toB] = quick.querySelectorAll('button');
    fromB.onclick = () => setTimes(0, undefined);
    toB.onclick = () => setTimes(undefined, null);
    const pick = ui.note('Select a box to choose when it shows. New boxes cover from the playhead to the end.');

    ui.heading('Boxes');
    const list = ui.el('div', 'list boxes');
    ctx.panel.append(list);
    ui.note('Draw over anything to hide. Drag the timeline handles to set when the selected box shows.');

    function setTimes(start, end) {
      const b = bx.list[bx.sel];
      if (!b) return;
      if (start !== undefined) b.start = ui.clamp(start, 0, (b.end ?? d) - 0.05);
      if (end !== undefined) b.end = end === null ? null : ui.clamp(end, b.start + 0.05, d);
      toTimeline();
      bx.layout();
      rows();
    }
    function toTimeline() {
      const b = bx.list[bx.sel];
      m.tl.ranges = b ? [{ start: b.start, end: b.end ?? d }] : [];
      m.tl.render();
      times.hidden = quick.hidden = !b;
      pick.hidden = !!b;
      if (b) { sIn.set(b.start); eIn.set(b.end ?? d); }
    }
    function fromTimeline() {
      const b = bx.list[bx.sel], r = m.tl.ranges[0];
      if (!b || !r) return;
      b.start = r3(r.start);
      b.end = r.end >= d - 0.01 ? null : r3(r.end);
      sIn.set(b.start);
      eIn.set(b.end ?? d);
      bx.layout();
      rows();
    }
    function rows() {
      list.replaceChildren(...bx.list.map((b, i) => {
        const li = ui.el('div', 'li' + (i === bx.sel ? ' on' : ''), `<span class="idx">${i + 1}</span><div class="grow"><b>Box ${i + 1}</b><span>${ui.tc(b.start)} – ${b.end == null ? 'end' : ui.tc(b.end)}</span></div><button class="icon" title="Remove">&#xE711;</button>`);
        li.onclick = () => { bx.select(i); m.pause(); m.seek(b.start); };
        $('button', li).onclick = (e) => { e.stopPropagation(); bx.remove(i); };
        return li;
      }));
      const n = bx.list.length;
      ui.status(n ? `${n} ${n === 1 ? 'box' : 'boxes'}` : 'Drag over the video to cover something');
    }
    toTimeline();
    rows();

    return {
      params: () => ({
        tool: 'redact_video',
        areas: bx.list.map((b) => ({ rect: { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.w), h: Math.round(b.h) }, start: r3(b.start), end: b.end == null ? null : r3(b.end) })),
        cover: { kind: cover },
        color: colour.rgba(),
      }),
      valid: () => bx.list.length > 0 || 'Draw a box over what you want to hide',
    };
  },
};
