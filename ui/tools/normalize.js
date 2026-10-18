Editors.normalize = {
  async mount(ctx) {
    const files = ctx.files;
    const PRESETS = [
      ['-14', 'Streaming · −14 LUFS', 'Spotify, YouTube, Apple Music and most apps'],
      ['-16', 'Podcast · −16 LUFS', 'Apple Podcasts and most podcast players'],
      ['-23', 'Broadcast · −23 LUFS', 'EBU R128, for TV and radio'],
      ['custom', 'Custom', 'Pick your own target'],
    ];
    const LO = -30, HI = -5;
    let target = -14, peak = -1, range = 11;

    const stage = ui.el('div', 'loud glass rise', `<small>Target loudness</small><div class="val"><b></b><span>LUFS</span></div>
      <div class="scale"><div class="fill"></div><div class="needle"></div>${[-23, -16, -14].map((v) => `<i style="left:${(v - LO) / (HI - LO) * 100}%"><span>${v}</span></i>`).join('')}</div>
      <div class="ends"><span>Quieter</span><span>Louder</span></div>
      <div class="peak"><span>Peaks stay below <b></b> dBTP</span><div class="bar"><div></div></div></div>
      <p class="files dim"></p>`);
    ctx.stage.append(stage);
    $('.files', stage).textContent = files.length > 1 ? `${files.length} files will all be matched to this loudness.` : files[0].name;

    ui.options('Target', PRESETS, '-14', (v) => {
      custom.closest('.field').hidden = v !== 'custom';
      if (v !== 'custom') { target = +v; ui.setRange(custom, target); }
      paint();
    });
    const custom = ui.range('Custom target', LO, HI, target, 0.5, (v) => `${v} LUFS`);
    custom.closest('.field').hidden = true;
    custom.addEventListener('input', () => { target = +custom.value; paint(); });
    const tp = ui.range('Peak limit', -9, 0, peak, 0.5, (v) => `${v} dBTP`);
    tp.addEventListener('input', () => { peak = +tp.value; paint(); });
    ui.note('Stops the loudest moments from clipping. −1 is safe for most uses.');
    const lra = ui.range('Loudness range', 1, 20, range, 0.5, (v) => `${v} LU`);
    lra.addEventListener('input', () => { range = +lra.value; paint(); });
    ui.note('How far quiet and loud parts may differ. Lower sounds more even; higher keeps more drama.');

    function paint() {
      const p = (target - LO) / (HI - LO) * 100;
      $('.val b', stage).textContent = String(target).replace('-', '−');
      $('.needle', stage).style.left = p + '%';
      $('.fill', stage).style.width = p + '%';
      $('.peak b', stage).textContent = String(peak).replace('-', '−');
      $('.peak .bar div', stage).style.width = (peak + 9) / 9 * 100 + '%';
      ui.status(`${target} LUFS · peaks ${peak} dBTP · range ${range} LU`);
      ui.check();
    }
    paint();

    return {
      params: () => ({ tool: 'normalize', target, true_peak: peak, range }),
      valid: () => [target, peak, range].every(isFinite) || 'Pick a target loudness',
    };
  },
};
