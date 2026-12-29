Editors.bleep = {
  async mount(ctx) {
    const m = await ui.media(ctx, { ranges: 'many', onChange: () => sync(), onSelect: () => sync() });
    const tl = m.tl, d = m.dur;
    const r3 = (v) => Math.round(v * 1000) / 1000;
    let silence = false;

    ui.seg('Replace with', [['beep', 'Beep'], ['silence', 'Silence']], 'beep', (v) => { silence = v === 'silence'; sync(); });
    ui.heading('Bleeps');
    const list = ui.el('div', 'list boxes');
    ctx.panel.append(list);
    const none = ui.note('Drag across the waveform over each word to bleep. Press B to add one at the playhead.');
    ui.note('Delete removes the selected bleep. Space plays it with the bleep so you can check it.');

    const add = () => {
      const start = ui.clamp(m.t, 0, Math.max(0, d - 0.6));
      tl.ranges.push({ start, end: Math.min(d, start + 0.6) });
      tl.sel = tl.ranges.length - 1;
      tl.render();
      sync();
    };
    const pickRange = () => tl.ranges[tl.sel] || (tl.ranges.length === 1 ? tl.ranges[0] : null);
    m.button('<span class="ico">&#xE710;</span> Bleep here', 'Add a short bleep at the playhead (B)', add);
    const playBtn = m.button('<span class="ico">&#xE768;</span> Play bleep', 'Play the selected bleep with a moment either side', () => {
      const r = pickRange();
      if (r) m.playRange(Math.max(0, r.start - 0.8), Math.min(d, r.end + 0.8));
    });
    document.addEventListener('keydown', (e) => {
      if (ui.typing(e) || e.ctrlKey || e.altKey || e.metaKey) return;
      if (e.key === 'b' || e.key === 'B') { e.preventDefault(); add(); }
    });

    // preview: mute the track inside a range and, for Beep, play a 1 kHz tone there
    let ac = null, osc = null, gain = null;
    const tone = (on) => {
      if (silence || !on) { if (gain) gain.gain.value = 0; return; }
      if (!ac) {
        try {
          ac = new AudioContext();
          osc = ac.createOscillator();
          gain = ac.createGain();
          osc.frequency.value = 1000;
          gain.gain.value = 0;
          osc.connect(gain);
          gain.connect(ac.destination);
          osc.start();
        } catch { return; }
      }
      gain.gain.value = 0.12;
    };
    m.onTime.push((t) => {
      const inside = m.playing && tl.ranges.some((r) => t >= r.start && t <= r.end);
      m.media.muted = inside;
      tone(inside);
    });
    m.media.addEventListener('pause', () => { m.media.muted = false; tone(false); });

    const merged = () => {
      const rs = tl.ranges.map((r) => [r.start, r.end]).sort((a, b) => a[0] - b[0]), out = [];
      for (const r of rs) { const l = out[out.length - 1]; if (l && r[0] <= l[1]) l[1] = Math.max(l[1], r[1]); else out.push([...r]); }
      return out.map(([a, b]) => [r3(a), r3(b)]);
    };
    function sync() {
      const order = tl.ranges.map((r, i) => [r, i]).sort((a, b) => a[0].start - b[0].start);
      list.replaceChildren(...order.map(([r, i], n) => {
        const li = ui.el('div', 'li' + (i === tl.sel ? ' on' : ''), `<span class="idx">${n + 1}</span><div class="grow"><b>${ui.tc(r.start)} – ${ui.tc(r.end)}</b><span>${ui.secs(r.end - r.start)}</span></div><button class="icon" title="Remove">&#xE711;</button>`);
        li.onclick = () => { tl.sel = i; tl.render(); m.pause(); m.seek(r.start); sync(); };
        $('button', li).onclick = (e) => { e.stopPropagation(); tl.ranges.splice(i, 1); tl.sel = -1; tl.render(); sync(); };
        return li;
      }));
      none.hidden = tl.ranges.length > 0;
      playBtn.disabled = !pickRange();
      const n = merged().length;
      ui.status(n ? `${n} ${n === 1 ? 'bleep' : 'bleeps'} · ${silence ? 'silence' : '1 kHz tone'}` : '');
      ui.check();
    }
    sync();

    return {
      params: () => ({ tool: 'bleep', ranges: merged(), silence }),
      valid: () => tl.ranges.length > 0 || 'Drag across the waveform to mark what to bleep',
    };
  },
};
