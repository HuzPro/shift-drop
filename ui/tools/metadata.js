Editors.metadata = {
  async mount(ctx) {
    const files = ctx.files, many = files.length > 1, f0 = files[0];
    const fam = ctx.kind === 'Pdf' ? 'pdf' : ['Video', 'Audio', 'Gif'].includes(ctx.kind) ? 'media' : 'image';
    const helper = { pdf: 'pdf_metadata', media: 'media_metadata', image: 'image_metadata' }[fam];
    // [label, tag written when the file has none of the aliases yet, aliases the readers may return]
    const FIELDS = {
      image: [
        ['Title', 'ImageDescription', ['ImageDescription', 'XPTitle', 'Title', 'Description', 'ObjectName']],
        ['Artist', 'Artist', ['Artist', 'Author', 'XPAuthor', 'Creator', 'By-line']],
        ['Comment', 'UserComment', ['UserComment', 'XPComment', 'Comment']],
        ['Copyright', 'Copyright', ['Copyright', 'Rights', 'CopyrightNotice']],
        ['Date taken', 'DateTimeOriginal', ['DateTimeOriginal', 'DateTime', 'CreateDate']],
      ],
      media: [
        ['Title', 'title', ['title']],
        ['Artist', 'artist', ['artist', 'author', 'album_artist']],
        ['Album', 'album', ['album']],
        ['Comment', 'comment', ['comment', 'description']],
        ['Copyright', 'copyright', ['copyright']],
        ['Date', 'date', ['date', 'year']],
        ['Genre', 'genre', ['genre']],
      ],
      pdf: [
        ['Title', 'Title', ['Title']],
        ['Author', 'Author', ['Author']],
        ['Subject', 'Subject', ['Subject']],
        ['Keywords', 'Keywords', ['Keywords']],
        ['Creator', 'Creator', ['Creator']],
      ],
    }[fam];
    const isLoc = (k) => /gps|location|latitude|longitude|geo|coordinates/i.test(k);
    const EXIF_DATE = /^\d{4}:\d{2}:\d{2} \d{2}:\d{2}:\d{2}$/;

    let tags = {}, failed = null;
    if (!many) {
      try { tags = (await sd.call(helper, f0.path)) || {}; } catch (e) { failed = e.message; }
    }
    const keys = Object.keys(tags);
    const pick = ([, def, aliases]) => {
      for (const a of aliases) { const hit = keys.find((k) => k.toLowerCase() === a.toLowerCase()); if (hit) return hit; }
      return def;
    };

    const stage = ui.el('div', 'stage-fill');
    ctx.stage.append(stage);
    if (many) {
      stage.innerHTML = `<div class="list big"><div class="sum"><b>${files.length} files</b><span class="dim">Only the remove options apply to several files at once.</span></div></div>`;
      for (const f of files) {
        const li = ui.el('div', 'li', '<span class="ico badge">&#xE8EC;</span><div class="grow"><b></b><span></span></div>');
        $('b', li).textContent = f.name;
        $('span', li).textContent = sd.fmtSize(f.size);
        stage.firstElementChild.append(li);
      }
    } else if (failed || !keys.length) {
      stage.classList.add('mid');
      ui.empty(stage, failed ? "Couldn't read the metadata" : 'No metadata in this file', failed || 'You can still add a title, author and more.');
    } else {
      const locs = keys.filter(isLoc).length;
      stage.innerHTML = `<div class="tags-head"><b>${keys.length} ${keys.length === 1 ? 'tag' : 'tags'}</b>${locs ? '<span class="tag"><span class="ico">&#xE707;</span> Has location</span>' : ''}</div><table class="tags"><tbody></tbody></table>`;
      const tb = $('tbody', stage);
      for (const k of keys) {
        const tr = ui.el('tr', isLoc(k) ? 'loc' : '', '<th></th><td></td>');
        $('th', tr).textContent = k;
        $('td', tr).textContent = tags[k] === '' ? '—' : tags[k];
        tr.dataset.k = k;
        tb.append(tr);
      }
    }

    const inputs = [];
    if (!many) {
      ui.heading('Details');
      for (const f of FIELDS) {
        const key = pick(f), was = tags[key] ?? '';
        const fl = ui.field(f[0], '<input type="text" spellcheck="false">');
        const i = $('input', fl);
        i.value = was;
        i.placeholder = f[1] === 'DateTimeOriginal' ? '2024:05:01 10:30:00' : 'Not set';
        i.title = `Saved as ${key}`;
        i.addEventListener('input', () => { fl.classList.toggle('changed', i.value.trim() !== was.trim()); mark(); });
        inputs.push({ key, was, i, date: f[1] === 'DateTimeOriginal' });
      }
      ui.note('Clear a field to remove that tag.');
    }
    ui.heading('Remove');
    const all = ui.toggle('Remove everything', false);
    ui.note(fam === 'pdf' ? 'Strips the title, author, dates and other document properties.' : 'Strips every tag, including camera or encoder details and location.');
    const loc = fam === 'pdf' ? null : ui.toggle('Remove location', false);
    if (loc && !many && !keys.some(isLoc) && keys.length) loc.closest('.field').querySelector('.grow').textContent = 'Remove location (none found)';
    all.addEventListener('change', mark);
    if (loc) loc.addEventListener('change', mark);

    function mark() {
      for (const x of inputs) x.i.disabled = all.checked;
      stage.classList.toggle('strip-all', all.checked);
      stage.classList.toggle('strip-loc', !!(loc && loc.checked));
      ui.check();
    }
    const set = () => {
      const out = {};
      if (all.checked) return out;
      for (const x of inputs) if (x.i.value.trim() !== x.was.trim()) out[x.key] = x.i.value.trim();
      return out;
    };
    ui.status(many ? `${files.length} files` : keys.length ? `${keys.length} tags` : '');

    return {
      params: () => ({ tool: 'metadata', strip_all: all.checked, strip_location: !!(loc && loc.checked), set: set() }),
      valid() {
        const bad = inputs.find((x) => x.date && !all.checked && x.i.value.trim() && x.i.value.trim() !== x.was.trim() && !EXIF_DATE.test(x.i.value.trim()));
        if (bad) return 'Write the date like 2024:05:01 10:30:00';
        return all.checked || (loc && loc.checked) || Object.keys(set()).length > 0 || 'Change a field or choose what to remove';
      },
    };
  },
};
