Editors.speed = {
  async mount(ctx) {
    const m = await ui.media(ctx, {});
    const PRESETS = [0.25, 0.5, 0.75, 1.25, 1.5, 2, 3, 4];
    let factor = 2, keep = true;
    const fmt = (f) => `${+f.toFixed(2)}×`;

    const out = ui.field('New length', '<div class="big"><b></b><span class="dim"></span></div>');
    const presets = ui.choice('Speed', PRESETS.map((p) => [String(p), fmt(p)]), String(factor), (v) => set(+v));
    // slider runs in log2 steps so 0.5× and 2× sit the same distance from 1×
    const slide = ui.range('Fine tune', -2, 2, Math.log2(factor), 0.01, (v) => fmt(Math.pow(2, v)));
    let quiet = false;
    slide.addEventListener('input', () => { if (!quiet) set(Math.round(Math.pow(2, +slide.value) * 100) / 100, true); });
    const pitch = m.info.has_audio ? ui.toggle('Keep the voice pitch', keep) : null;
    if (pitch) pitch.addEventListener('change', () => { keep = pitch.checked; apply(); });
    ui.note(m.info.has_audio ? 'With pitch kept, voices sound natural at any speed. Turn it off for the chipmunk effect.' : 'This video has no sound, so only the picture changes speed.');
    ui.note('Press Space to preview at the new speed.');

    function apply() {
      m.media.playbackRate = factor;
      m.media.preservesPitch = keep;
    }
    function set(f, fromSlider) {
      factor = ui.clamp(f, 0.25, 4);
      presets.set(String(PRESETS.find((p) => Math.abs(p - factor) < 0.001) ?? ''));
      if (!fromSlider) { quiet = true; ui.setRange(slide, Math.log2(factor)); quiet = false; }
      slide.closest('.field').querySelector('output').textContent = fmt(factor);
      $('b', out).textContent = ui.tc(m.dur / factor);
      $('span', out).textContent = `from ${ui.tc(m.dur)}`;
      ui.status(factor > 1 ? `${fmt(factor)} faster` : factor < 1 ? `${fmt(1 / factor)} slower` : 'Normal speed');
      apply();
      ui.check();
    }
    set(factor);

    return {
      params: () => ({ tool: 'speed', factor: Math.round(factor * 100) / 100, keep_pitch: keep }),
      valid: () => Math.abs(factor - 1) > 0.004 || 'Pick a speed other than 1×',
    };
  },
};
