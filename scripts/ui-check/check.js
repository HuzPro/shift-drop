// Headless check for the tool editor windows: boots ui/editor.html in a fake DOM for every editor,
// answers the back-end helpers with fixture data, mounts the editor and checks the Params JSON it
// produces against the shapes in src/tools.rs. Writes params.json for tests/editor_params.rs.
// Run: node scripts/ui-check/check.js
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { makeDom } = require('./dom');

const ROOT = path.resolve(__dirname, '..', '..');
const UI = path.join(ROOT, 'ui');
const PREV = 'C:\\Users\\Test\\AppData\\Local\\Temp\\ShiftDrop\\previews';
const MEDIA = 'D:\\Media\\Ünïcode folder';

// ---- shapes from src/tools.rs ----
const fail = (msg) => { throw new Error(msg); };
const num = (lo = -Infinity, hi = Infinity) => (v, p) => (typeof v === 'number' && isFinite(v) && v >= lo && v <= hi) || fail(`${p}: ${JSON.stringify(v)} isn't a number in ${lo}..${hi}`);
const int = (lo, hi) => (v, p) => (Number.isInteger(v) && v >= lo && v <= hi) || fail(`${p}: ${JSON.stringify(v)} isn't an integer in ${lo}..${hi}`);
const u8 = int(0, 255), u16 = int(0, 65535), u32 = int(0, 4294967295), u64 = int(0, Number.MAX_SAFE_INTEGER);
const bool = (v, p) => typeof v === 'boolean' || fail(`${p}: not a bool`);
const str = (v, p) => typeof v === 'string' || fail(`${p}: not a string`);
const lit = (...ok) => (v, p) => ok.includes(v) || fail(`${p}: ${JSON.stringify(v)} not one of ${ok.join(', ')}`);
const opt = (t) => (v, p) => v === null || t(v, p);
const arr = (t, min = 0) => (v, p) => { Array.isArray(v) || fail(`${p}: not an array`); v.length >= min || fail(`${p}: fewer than ${min} items`); v.forEach((x, i) => t(x, `${p}[${i}]`)); return true; };
const tup = (...ts) => (v, p) => { (Array.isArray(v) && v.length === ts.length) || fail(`${p}: not a ${ts.length}-tuple`); ts.forEach((t, i) => t(v[i], `${p}[${i}]`)); return true; };
const obj = (shape) => (v, p) => {
  (v && typeof v === 'object' && !Array.isArray(v)) || fail(`${p}: not an object`);
  for (const k of Object.keys(v)) k in shape || fail(`${p}: unexpected key ${k}`);
  for (const [k, t] of Object.entries(shape)) { k in v || fail(`${p}: missing ${k}`); t(v[k], `${p}.${k}`); }
  return true;
};
const map = (t) => (v, p) => { (v && typeof v === 'object' && !Array.isArray(v)) || fail(`${p}: not a map`); Object.entries(v).forEach(([k, x]) => t(x, `${p}[${k}]`)); return true; };
const tagged = (tag, variants) => (v, p) => {
  const t = v && v[tag];
  (t in variants) || fail(`${p}: ${tag} ${JSON.stringify(t)} not one of ${Object.keys(variants).join(', ')}`);
  if (typeof variants[t] === 'function') return variants[t](v, p);
  const { [tag]: _, ...rest } = v;
  return obj(variants[t])(rest, `${p}<${t}>`);
};
const f64 = num(), Rect = obj({ x: f64, y: f64, w: num(0), h: num(0) }), Color = obj({ r: u8, g: u8, b: u8, a: u8 }), Pt = tup(f64, f64);
const Cover = tagged('kind', { solid: {}, blur: {}, pixelate: {} });
const Squeeze = tagged('mode', { level: { level: lit('Light', 'Medium', 'Strong') }, percent: { percent: int(1, 100) }, target_kb: { kb: u64 }, quality: { quality: int(1, 100) } });
const adj = num(-100, 100);
const Mark = tagged('kind', {
  arrow: { from: Pt, to: Pt, color: Color, width: num(0) },
  line: { from: Pt, to: Pt, color: Color, width: num(0) },
  rect: { rect: Rect, color: Color, width: num(0), fill: opt(Color), radius: num(0) },
  ellipse: { rect: Rect, color: Color, width: num(0), fill: opt(Color) },
  pen: { points: arr(Pt, 2), color: Color, width: num(0) },
  highlight: { rect: Rect, color: Color },
  text: { at: Pt, text: str, size: num(1), color: Color, background: opt(Color) },
  callout: { at: Pt, number: u32, color: Color, size: num(1) },
  magnify: { at: Pt, source: Pt, radius: num(1), zoom: num(1) },
});
const PARAMS = tagged('tool', {
  compress: { squeeze: Squeeze, max_side: opt(u32), format: opt(lit('Jpg', 'Png', 'Webp', 'Avif')) },
  crop_image: { rect: opt(Rect), rotate: lit(0, 90, 180, 270), flip_h: bool, flip_v: bool },
  edit_image: Object.fromEntries(['exposure', 'contrast', 'highlights', 'shadows', 'saturation', 'vibrance', 'temperature', 'tint', 'sharpness', 'clarity', 'dehaze', 'noise_reduction', 'vignette'].map((k) => [k, adj]).concat([['grain', num(0, 100)]])),
  annotate: { marks: arr(Mark) },
  redact_image: { areas: arr(Rect), cover: Cover, color: Color },
  metadata: { strip_all: bool, strip_location: bool, set: map(str) },
  collage: { order: arr(str, 1), layout: lit('Grid', 'Row', 'Column', 'Featured'), width: u32, spacing: u32, radius: u32, background: Color },
  trim: { start: num(0), end: opt(num(0)), trim_silence: bool },
  crop_video: { rect: Rect },
  speed: { factor: num(0.25, 4), keep_pitch: bool },
  snapshot: { times: arr(num(0)), every: num(0) },
  split: (v, p) => { const { tool: _, ...rest } = v; return tagged('mode', { at: { points: arr(num(0)) }, equal: { parts: int(2, 1000) }, each_page: {} })(rest, p); },
  join: { order: arr(str, 2) },
  redact_video: { areas: arr(obj({ rect: Rect, start: num(0), end: opt(num(0)) })), cover: Cover, color: Color },
  normalize: { target: num(-70, 0), true_peak: num(-20, 0), range: num(1, 50) },
  channels: { mono: bool, left_db: num(-24, 12), right_db: num(-24, 12), swap: bool },
  visualize: { still: bool, aspect: lit('Landscape', 'Portrait', 'Square'), color: Color, background: Color, image: lit(null) },
  bleep: { ranges: arr(tup(num(0), num(0))), silence: bool },
  merge: { order: arr(str, 2) },
  organize: { pages: arr(obj({ page: u32, rotate: lit(0, 90, 180, 270) }), 1) },
  redact_pdf: { areas: arr(tup(u32, Rect)), terms: arr(str), color: Color },
});
const TOOL_OF = {
  compress_image: 'compress', compress_media: 'compress', compress_pdf: 'compress', crop_image: 'crop_image', edit_image: 'edit_image',
  annotate_image: 'annotate', redact_image: 'redact_image', metadata: 'metadata', collage: 'collage', trim_media: 'trim',
  crop_video: 'crop_video', speed: 'speed', snapshot: 'snapshot', split_video: 'split', join: 'join', redact_video: 'redact_video',
  normalize: 'normalize', channels: 'channels', visualize: 'visualize', bleep: 'bleep', merge: 'merge', organize: 'organize', redact_pdf: 'redact_pdf',
};

// ---- fixture back-end ----
const base = (p) => p.split('\\').pop();
const waveform = (n) => Array.from({ length: n }, (_, i) => Math.abs(Math.sin(i / 7)) * (0.3 + 0.7 * ((i * 7919) % 13) / 13));
function backend(kind, fail = new Set()) {
  return (fn, args) => {
    if (fail.has(fn) || fail.has('*')) throw new Error(`${fn} isn't built yet`);
    const p = args[0];
    switch (fn) {
      case 'image_preview': return `${PREV}\\${base(p)}-${args[1]}.png`;
      case 'image_dimensions': return [4032, 3024];
      case 'image_metadata': return { Dimensions: '4032 × 3024', Camera: 'Canon EOS R6', 'Date taken': '2024-05-01 10:00:00', Author: 'Huz', 'GPS latitude': '51.500000', 'GPS longitude': '-0.120000', Title: 'Résumé ✓ 写真', Copyright: '' };
      case 'detect_faces': return [{ x: 100, y: 120, w: 200, h: 220 }, { x: 900, y: 300, w: 180, h: 200 }, { x: 100, y: 120, w: 200, h: 220 }];
      case 'detect_text': return [['Hello', { x: 10, y: 20, w: 80, h: 24 }], ['secret', { x: 120, y: 20, w: 70, h: 24 }], ['SECRET', { x: 300, y: 400, w: 90, h: 24 }], ['', { x: 0, y: 0, w: 4, h: 4 }], ['写真', { x: 500, y: 60, w: 50, h: 24 }]];
      case 'media_probe': return kind === 'Audio'
        ? { duration: 214.6, width: 0, height: 0, fps: 0, has_video: false, has_audio: true, video_codec: '', audio_codec: 'mp3', audio_channels: 2, size_bytes: 8_600_000 }
        : { duration: 83.4, width: 1920, height: 1080, fps: 29.97, has_video: true, has_audio: kind !== 'Gif', video_codec: 'h264', audio_codec: 'aac', audio_channels: 2, size_bytes: 52_428_800 };
      case 'media_playable': return p;
      case 'media_waveform': return waveform(args[1] || 800);
      case 'media_frame': return `${PREV}\\${base(p)}-${(+args[1]).toFixed(2)}.png`;
      case 'media_metadata': return { title: 'Song', artist: 'Someone', encoder: 'Lavf60.3', location: '+51.5000-000.1200/', creation_time: '2024-05-01T10:00:00Z' };
      case 'pdf_page_count': return 7;
      case 'pdf_page_size': return args[1] === 1 ? [792, 612] : [612, 792];
      case 'pdf_render_page': return `${PREV}\\${base(p)}-p${args[1]}-${args[2]}.png`;
      case 'pdf_find_text': return args[1] ? [[0, { x: 72, y: 100, w: 40, h: 12 }], [2, { x: 300, y: 500, w: 44, h: 12 }], [2, { x: 100, y: 520, w: 44, h: 12 }]] : [];
      case 'pdf_metadata': return { Title: 'Quarterly report', Author: 'Huz', Producer: 'Microsoft Word', CreationDate: "D:20240501100000Z" };
      case 'file_info': return { path: p, name: base(p), size: 1000 };
      case 'estimate': return 1_234_567;
      default: throw new Error(`Unknown helper ${fn}`);
    }
  };
}

function boot(sc) {
  const files = sc.files.map((n, i) => ({ path: `${MEDIA}\\${n}`, name: n, size: [3_400_000, 12_000, 950_000_000, 0][i % 4] || 1, kind: sc.kind }));
  const posts = [];
  let ctx;
  const errors = [];
  const { doc, win, globals, Event, parse } = makeDom({
    imgSize: (src) => /p1-/.test(src) ? [1100, 850] : /-p\d+-/.test(src) ? [850, 1100] : [1200, 900],
    loadScript: (el) => {
      const src = el.getAttribute('src');
      const file = path.join(UI, src);
      if (!fs.existsSync(file)) { el.dispatchEvent(new Event('error')); return; }
      try { vm.runInContext(fs.readFileSync(file, 'utf8'), ctx, { filename: src }); } catch (e) { errors.push(e); }
      el.dispatchEvent(new Event('load'));
    },
  });
  const listeners = [];
  const call = backend(sc.kind, new Set(sc.fail || []));
  const send = (m) => setTimeout(() => (process.env.DEBUG && console.log("send", m.t, listeners.length), listeners).forEach((fn) => { try { fn({ data: m }); } catch (e) { errors.push(e); } }), 0);
  globals.chrome = {
    webview: {
      addEventListener: (t, fn) => listeners.push(fn),
      postMessage: (s) => {
        const m = JSON.parse(s);
        posts.push(m);
        if (m.t === 'ready') {
          send({ t: 'theme', dark: !!sc.dark, solid: false, accent1: '#ff9a5c', accent2: '#ff621f' });
          send({
            t: 'init', editor: sc.key, tool: sc.tool || 'Compress', kind: sc.kind, title: 'Tool', files,
            hosts: { 'previews.shiftdrop': PREV, 'media.shiftdrop': MEDIA },
            prefs: { compress_level: 'Strong', jpg_quality: 90 },
          });
        }
        if (m.t === 'call') {
          setTimeout(() => {
            try { send({ t: 'result', id: m.id, ok: true, value: JSON.parse(JSON.stringify(call(m.fn, m.args))) }); } catch (e) { send({ t: 'result', id: m.id, ok: false, error: e.message }); }
          }, 1);
        }
      },
    },
  };
  ctx = vm.createContext({ ...globals, performance, console, setTimeout, clearTimeout, setInterval, clearInterval, queueMicrotask, structuredClone, Promise, Math, JSON, Date, URL, Intl, TextEncoder });
  ctx.window = ctx;
  ctx.self = ctx;
  ctx.globalThis = ctx;
  ctx.addEventListener = (t, fn, o) => win.addEventListener(t, fn, o);
  const html = fs.readFileSync(path.join(UI, 'editor.html'), 'utf8');
  const body = html.slice(html.indexOf('<body>') + 6, html.indexOf('</body>'));
  parse(body, doc.body);
  return { ctx, doc, win, posts, errors, Event, files, fire: () => win._fire(new Event('DOMContentLoaded'), null) };
}

const tick = (ms = 5) => new Promise((r) => setTimeout(r, ms));
async function settle(env) {
  for (let i = 0; i < 400; i++) {
    await tick(5);
    const busy = env.doc.querySelector('#busy');
    if (env.posts.some((p) => p.t === 'ready') && busy && !busy.classList.contains('on') && env.doc.querySelector('#title').textContent) break;
  }
  await tick(80);
}

// Helpers scenarios use to poke the page like a user would.
function api(env) {
  const { doc, ctx, Event } = env;
  const ev = (type, init) => new Event(type, { bubbles: true, cancelable: true, button: 0, pointerId: 1, ...init });
  return {
    doc,
    eval: (code) => vm.runInContext(code, ctx),
    $: (q) => doc.querySelector(q),
    $$: (q) => [...doc.querySelectorAll(q)],
    button(text) {
      const b = [...doc.querySelectorAll("button")].find((x) => x.textContent.replace(/[-]/g, '').trim() === text || x.title.startsWith(text));
      if (!b) throw new Error(`no button "${text}"`);
      b.click();
      return b;
    },
    input(el, value) { el.value = value; el.dispatchEvent(ev('input')); el.dispatchEvent(ev('change')); },
    key(key, init = {}) { (doc.activeElement || doc.body).dispatchEvent(ev('keydown', { key, ...init })); },
    drag(el, pts) {
      const [first, ...rest] = pts;
      el.dispatchEvent(ev('pointerdown', { clientX: first[0], clientY: first[1] }));
      for (const p of rest) el.dispatchEvent(ev('pointermove', { clientX: p[0], clientY: p[1] }));
      const last = pts[pts.length - 1];
      el.dispatchEvent(ev('pointerup', { clientX: last[0], clientY: last[1] }));
    },
    tick,
  };
}

const S = (key, kind, files, extra = {}) => ({ key, kind, files, name: extra.name || `${key} (${kind}${files.length > 1 ? ` x${files.length}` : ''})`, ...extra });
const scenarios = [
  S('compress_image', 'Image', ['photo.jpg'], { valid: true }),
  S('compress_image', 'Image', ['a.jpg', 'b.png', 'c.heic', 'd.jpg'], { valid: true }),
  S('compress_image', 'Image', ['photo.jpg'], { name: 'compress_image target size', valid: true, act: async (a) => { a.button('Target'); await a.tick(20); }, expect: (p) => p.squeeze.mode === 'target_kb' && p.squeeze.kb > 0 }),
  S('compress_media', 'Video', ['clip.mp4'], { valid: true }),
  S('compress_media', 'Audio', ['song.mp3'], { valid: true }),
  S('compress_media', 'Gif', ['anim.gif'], { valid: true }),
  S('compress_media', 'Video', ['a.mp4', 'b.mov'], { valid: true }),
  S('compress_pdf', 'Pdf', ['report.pdf'], { valid: true }),
  S('compress_pdf', 'Pdf', ['a.pdf', 'b.pdf', 'c.pdf'], { valid: true }),
  S('crop_image', 'Image', ['photo.jpg'], { valid: true }),
  S('edit_image', 'Image', ['photo.jpg'], { valid: false }),
  S('edit_image', 'Image', ['photo.jpg'], { name: 'edit_image moved', valid: true, act: async (a) => { a.input(a.$$('#panel input[type=range]')[0], 40); await a.tick(20); }, expect: (p) => p.exposure === 40 }),
  S('annotate_image', 'Image', ['shot.png'], { valid: false }),
  S('annotate_image', 'Image', ['shot.png'], {
    name: 'annotate_image drawn', valid: true,
    act: async (a) => {
      const ov = a.$('#stage .overlay') || a.$('#stage canvas');
      a.drag(ov, [[100, 100], [200, 160], [300, 220]]);
      a.key('r'); a.drag(ov, [[50, 50], [120, 140]]);
      a.key('p'); a.drag(ov, [[10, 10], [20, 30], [40, 35], [60, 80]]);
      a.key('n'); a.drag(ov, [[400, 300]]); a.drag(ov, [[420, 320]]);
      a.key('m'); a.drag(ov, [[300, 200]]);
      a.key('h'); a.drag(ov, [[20, 300], [200, 330]]);
      a.key('e'); a.drag(ov, [[500, 100], [600, 200]]);
      a.key('l'); a.drag(ov, [[10, 400], [300, 420]]);
      await a.tick(20);
    },
    expect: (p) => ['arrow', 'rect', 'pen', 'callout', 'magnify', 'highlight', 'ellipse', 'line'].every((k) => p.marks.some((m) => m.kind === k)) && p.marks.filter((m) => m.kind === 'callout').map((m) => m.number).join() === '1,2',
  }),
  S('redact_image', 'Image', ['id.jpg'], { valid: false }),
  S('redact_image', 'Image', ['id.jpg'], { name: 'redact_image faces', valid: true, act: async (a) => { a.button('Find faces'); await a.tick(60); }, expect: (p) => p.areas.length === 2 }),
  S('metadata', 'Image', ['photo.jpg'], { valid: false }),
  S('metadata', 'Image', ['photo.jpg'], { name: 'metadata strip location', valid: true, act: async (a) => { const t = a.$$('#panel input[type=checkbox]'); t[t.length - 1].checked = true; t[t.length - 1].dispatchEvent(new (a.eval('Event'))('change', { bubbles: true })); await a.tick(20); }, expect: (p) => p.strip_location }),
  S('metadata', 'Video', ['clip.mp4'], { valid: false }),
  S('metadata', 'Audio', ['song.mp3'], { valid: false }),
  S('metadata', 'Pdf', ['report.pdf'], { valid: false }),
  S('metadata', 'Image', ['a.jpg', 'b.jpg'], { valid: false }),
  S('collage', 'Image', ['a.jpg', 'b.jpg', 'c.jpg', 'd.jpg', 'e.jpg'], { valid: true }),
  S('trim_media', 'Video', ['clip.mp4'], { valid: false }),
  S('trim_media', 'Video', ['clip.mp4'], { name: 'trim_media in/out keys', valid: true, act: async (a) => { a.key('ArrowRight', { shiftKey: true }); a.key('ArrowRight', { shiftKey: true }); a.key('i'); a.key('ArrowRight', { shiftKey: true }); a.key('o'); await a.tick(30); }, expect: (p) => p.start > 1.9 && p.start < 2.1 && p.end > 2.9 && p.end < 3.1 }),
  S('trim_media', 'Audio', ['song.mp3'], { valid: false }),
  S('crop_video', 'Video', ['clip.mp4'], { valid: false }),
  S('crop_video', 'Video', ['clip.mp4'], { name: 'crop_video square', valid: true, act: async (a) => { a.button('1:1'); await a.tick(20); }, expect: (p) => p.rect.w === p.rect.h && p.rect.w % 2 === 0 && p.rect.x % 2 === 0 }),
  S('speed', 'Video', ['clip.mp4'], { valid: true }),
  S('snapshot', 'Video', ['clip.mp4'], { valid: false }),
  S('snapshot', 'Video', ['clip.mp4'], { name: 'snapshot add frame', valid: true, act: async (a) => { a.key('ArrowRight', { shiftKey: true }); a.button('Add frame'); await a.tick(30); }, expect: (p) => p.times.length === 1 }),
  S('split_video', 'Video', ['clip.mp4'], { valid: false }),
  S('split_video', 'Video', ['clip.mp4'], { name: 'split_video equal', valid: true, act: async (a) => { a.button('Equal parts'); await a.tick(20); }, expect: (p) => p.mode === 'equal' && p.parts >= 2 }),
  S('join', 'Video', ['a.mp4', 'b.mp4', 'c.mov'], { valid: true }),
  S('join', 'Audio', ['a.mp3', 'b.wav'], { valid: true }),
  S('redact_video', 'Video', ['clip.mp4'], { valid: false }),
  S('normalize', 'Audio', ['song.mp3'], { valid: true }),
  S('normalize', 'Audio', ['a.mp3', 'b.flac', 'c.wav'], { valid: true }),
  S('channels', 'Audio', ['song.mp3'], { valid: false }),
  S('channels', 'Audio', ['song.mp3'], { name: 'channels mono', valid: true, act: async (a) => { const t = a.$('#panel input[type=checkbox]'); t.checked = true; t.dispatchEvent(new (a.eval('Event'))('change', { bubbles: true })); await a.tick(20); }, expect: (p) => p.mono }),
  S('visualize', 'Audio', ['song.mp3'], { valid: true }),
  S('bleep', 'Audio', ['song.mp3'], { valid: false }),
  S('merge', 'Pdf', ['a.pdf', 'b.pdf', 'c.pdf'], { valid: true }),
  S('organize', 'Pdf', ['report.pdf'], { valid: false }),
  S('organize', 'Pdf', ['report.pdf'], { name: 'organize rotate', valid: true, act: async (a) => { a.key('a', { ctrlKey: true }); a.key('r'); await a.tick(30); }, expect: (p) => p.pages.length === 7 && p.pages.every((x) => x.rotate === 90) }),
  S('redact_pdf', 'Pdf', ['report.pdf'], { valid: false }),
  S('redact_pdf', 'Pdf', ['report.pdf'], { name: 'redact_pdf search', valid: true, act: async (a) => { const i = a.$('#panel input[type=text]'); a.input(i, 'secret'); a.button('Find'); await a.tick(60); }, expect: (p) => p.areas.length === 3 && p.areas.every((x) => x[1].w > 0) }),
  S('metadata', 'Image', ['photo.jpg'], {
    name: 'metadata edits a title in unicode and clears the artist', valid: true,
    act: async (a) => { const [title, artist] = a.$$('#panel input[type=text]'); a.input(title, '  Résumé ✓ 写真 — 2  '); title.dispatchEvent(new (a.eval('Event'))('blur')); a.input(artist, ''); await a.tick(20); },
    expect: (p) => p.set.Title === 'Résumé ✓ 写真 — 2' && p.set.Author === '' && Object.keys(p.set).length === 2,
  }),
  S('metadata', 'Image', ['photo.jpg'], {
    name: 'metadata rejects a badly written date', valid: false,
    act: async (a) => { const inputs = a.$$('#panel input[type=text]'); a.input(inputs[inputs.length - 1], '1st May 2024'); await a.tick(20); },
  }),
  S('compress_image', 'Image', ['photo.jpg'], {
    name: 'compress_image refuses a tiny custom side', valid: false,
    act: async (a) => { a.button('Custom'); a.input(a.$('#panel input[min="16"]'), '8'); await a.tick(20); },
  }),
  S('compress_image', 'Image', ['photo.jpg'], {
    name: 'compress_image custom side and webp', valid: true,
    act: async (a) => { a.button('Custom'); a.input(a.$('#panel input[min="16"]'), '1000'); a.button('WEBP'); await a.tick(20); },
    expect: (p) => p.max_side === 1000 && p.format === 'Webp',
  }),
  S('redact_video', 'Video', ['clip.mp4'], {
    name: 'redact_video draws a box from the playhead', valid: true,
    act: async (a) => { a.key('ArrowRight', { shiftKey: true }); a.drag(a.$('#stage .overlay'), [[100, 100], [200, 180], [260, 220]]); await a.tick(20); },
    expect: (p) => p.areas.length === 1 && p.areas[0].start === 1 && p.areas[0].end === null && p.areas[0].rect.w > 0,
  }),
  S('bleep', 'Audio', ['song.mp3'], {
    name: 'bleep marks two words and merges overlaps', valid: true,
    act: async (a) => { const tl = a.$('#stage .timeline'); a.drag(tl, [[100, 20], [140, 20]]); a.drag(tl, [[130, 20], [170, 20]]); a.drag(tl, [[500, 20], [520, 20]]); a.button('Silence'); await a.tick(20); },
    expect: (p) => p.silence && p.ranges.length === 2 && p.ranges[0][0] < p.ranges[0][1] && p.ranges[0][1] < p.ranges[1][0],
  }),
  S('split_video', 'Video', ['clip.mp4'], {
    name: 'split_video adds points by clicking the timeline', valid: true,
    act: async (a) => { const tl = a.$('#stage .timeline'); a.drag(tl, [[200, 20]]); a.drag(tl, [[600, 20]]); a.drag(tl, [[601, 20]]); await a.tick(20); },
    expect: (p) => p.mode === 'at' && p.points.length === 2 && p.points[0] < p.points[1],
  }),
  S('trim_media', 'Video', ['clip.mp4'], {
    name: 'trim_media takes typed timecodes', valid: true,
    act: async (a) => { const [s, e] = a.$$('#panel input.tcbox'); a.input(s, '0:05.5'); s.dispatchEvent(new (a.eval('Event'))('blur')); a.input(e, '1:10'); e.dispatchEvent(new (a.eval('Event'))('blur')); await a.tick(20); },
    expect: (p) => p.start === 5.5 && p.end === 70,
  }),
  S('join', 'Video', ['a.mp4', 'b.mp4', 'c.mov'], {
    name: 'join reorders with Alt+Down', valid: true,
    act: async (a) => { await a.tick(60); const li = a.$('#stage .li'); li.focus(); a.key('ArrowDown', { altKey: true }); await a.tick(20); },
    expect: (p) => p.order[0].endsWith('b.mp4') && p.order[1].endsWith('a.mp4'),
  }),
  S('collage', 'Image', ['a.jpg', 'b.jpg', 'c.jpg'], {
    name: 'collage leaves one image out and goes featured', valid: true,
    act: async (a) => { a.$('#panel .list .li button').click(); a.button('Featured'); await a.tick(20); },
    expect: (p) => p.order.length === 2 && p.layout === 'Featured',
  }),
  S('speed', 'Video', ['clip.mp4'], {
    name: 'speed preset stays exact', valid: true,
    act: async (a) => { a.button('3×'); await a.tick(20); },
    expect: (p) => p.factor === 3,
  }),
  S('channels', 'Audio', ['song.mp3'], {
    name: 'channels boosts the right side', valid: true,
    act: async (a) => { a.input(a.$$('#panel input[type=range]')[1], '-6.5'); await a.tick(20); },
    expect: (p) => p.right_db === -6.5 && p.left_db === 0 && !p.mono,
  }),
  S('normalize', 'Audio', ['song.mp3'], {
    name: 'normalize picks broadcast', valid: true,
    act: async (a) => { [...a.$$('#panel .opts button')][2].click(); await a.tick(20); },
    expect: (p) => p.target === -23,
  }),
  S('organize', 'Pdf', ['report.pdf'], {
    name: 'organize duplicates and deletes', valid: true,
    act: async (a) => { a.$$('#stage .tile')[2].click(); a.key('d', { ctrlKey: true }); a.$$('#stage .tile')[0].click(); a.key('Delete'); await a.tick(20); },
    expect: (p) => p.pages.length === 7 && p.pages[0].page === 1 && p.pages[2].page === 2 && p.pages[1].page === 2,
  }),
  // helpers failing must leave a friendly empty state, not a crash
  ...['edit_image', 'annotate_image', 'redact_image', 'crop_image'].map((k) => S(k, 'Image', ['x.jpg'], { name: `${k} with no back-end`, fail: ['*'], broken: true })),
  ...['trim_media', 'crop_video', 'speed', 'snapshot', 'split_video', 'redact_video'].map((k) => S(k, 'Video', ['x.mp4'], { name: `${k} with no back-end`, fail: ['*'], broken: true })),
  ...['organize', 'redact_pdf'].map((k) => S(k, 'Pdf', ['x.pdf'], { name: `${k} with no back-end`, fail: ['*'], broken: true })),
  S('bleep', 'Audio', ['x.mp3'], { name: 'bleep with no back-end', fail: ['*'], broken: true }),
  S('compress_image', 'Image', ['x.jpg'], { name: 'compress_image with no back-end', fail: ['*'], degraded: true, valid: true }),
  S('compress_media', 'Video', ['x.mp4'], { name: 'compress_media with no back-end', fail: ['*'], degraded: true, valid: true }),
  S('compress_pdf', 'Pdf', ['x.pdf'], { name: 'compress_pdf with no back-end', fail: ['*'], degraded: true, valid: true }),
  S('metadata', 'Image', ['x.jpg'], { name: 'metadata with no back-end', fail: ['*'], degraded: true, valid: false }),
  ...['visualize', 'channels', 'normalize'].map((k) => S(k, 'Audio', ['x.mp3'], { name: `${k} with no back-end`, fail: ['*'] })),
  S('merge', 'Pdf', ['a.pdf', 'b.pdf'], { name: 'merge with no back-end', fail: ['*'], valid: true }),
  S('trim_media', 'Video', ['clip.mp4'], { name: 'trim_media without frames', fail: ['media_frame', 'media_playable'], valid: false }),
  S('collage', 'Image', ['a.jpg', 'b.jpg'], { name: 'collage with no previews', fail: ['image_preview'], valid: true }),
  S('join', 'Video', ['a.mp4', 'b.mp4'], { name: 'join with no probe', fail: ['media_probe', 'media_frame'], valid: true }),
];

(async () => {
  const only = process.argv[2];
  const out = [];
  let bad = 0;
  for (const dir of [UI, path.join(UI, 'tools')]) {
    for (const f of fs.readdirSync(dir).filter((n) => n.endsWith('.js'))) {
      try { new vm.Script(fs.readFileSync(path.join(dir, f), 'utf8'), { filename: f }); } catch (e) { bad++; console.log(`FAIL syntax ${f}: ${e.message}`); }
    }
  }
  for (const sc of scenarios) {
    if (only && !sc.name.startsWith(only)) continue;
    const env = boot(sc);
    const problems = [];
    const oldErr = process.listeners('unhandledRejection');
    const onRej = (e) => problems.push('unhandled: ' + (e && e.stack || e));
    process.removeAllListeners('unhandledRejection');
    process.on('unhandledRejection', onRej);
    try {
      await tick(20);
      env.fire();
      await settle(env);
      const a = api(env);
      if (process.env.DEBUG) console.log(a.$('#title').textContent, a.$('#subtitle').textContent, a.$('#body').className, a.eval('typeof Editors + Object.keys(Editors)'), [...a.$$('script')].map((s) => s.getAttribute('src')), JSON.stringify(env.posts).slice(0, 2000), a.$('#status').textContent, a.$('#stage').innerHTML.slice(0, 1500));
      const ed = a.eval(`typeof Editors[${JSON.stringify(sc.key)}]`);
      if (ed !== 'object') problems.push(`Editors.${sc.key} isn't registered`);
      const status = a.$('#status').textContent;
      const mounted = a.eval('!!current');
      if (sc.broken) {
        if (mounted) problems.push('expected an empty state but the editor mounted');
        if (!a.$('#stage .empty')) problems.push('no empty state in the stage');
        if (!a.$('#apply').disabled) problems.push('Save copy should be disabled');
      } else if (!mounted) problems.push(`editor didn't mount: ${status}`);
      else {
        if (sc.degraded && !a.$('#stage .empty')) problems.push('no empty state in the stage');
        if (sc.act) await sc.act(a);
        await tick(30);
        const valid = a.eval('current.valid ? current.valid() : true');
        if (sc.valid !== undefined && (valid === true) !== sc.valid) problems.push(`valid() is ${JSON.stringify(valid)}, expected ${sc.valid ? 'true' : 'a message'}`);
        if (valid !== true && (typeof valid !== 'string' || !valid)) problems.push('valid() should return true or a sentence');
        if (valid !== true && !a.$('#apply').disabled) problems.push('Save copy should look disabled when invalid');
        const p = JSON.parse(JSON.stringify(await a.eval('current.params()')));
        try { PARAMS(p, 'params'); } catch (e) { problems.push(e.message); }
        if (p.tool !== TOOL_OF[sc.key]) problems.push(`tool tag ${p.tool}, expected ${TOOL_OF[sc.key]}`);
        if (sc.expect && !sc.expect(p)) problems.push('unexpected params: ' + JSON.stringify(p).slice(0, 400));
        if (valid === true) {
          a.$('#apply').click();
          await tick(30);
          const ap = env.posts.find((x) => x.t === 'apply');
          if (!ap) problems.push('Save copy sent nothing');
          else if (JSON.stringify(ap.params) !== JSON.stringify(p)) problems.push('applied params differ from params()');
        }
        if (process.env.SHOW) console.log(JSON.stringify(p));
        out.push({ name: sc.name, params: p });
      }
      // Escape closes; mounted editors must not throw on resize/theme
      a.eval("document.documentElement.classList.add('dark')");
      await tick(20);
    } catch (e) {
      problems.push(e.stack || String(e));
    }
    problems.push(...env.errors.map((e) => 'script error: ' + (e.stack || e)));
    process.removeListener('unhandledRejection', onRej);
    oldErr.forEach((l) => process.on('unhandledRejection', l));
    if (problems.length) { bad++; console.log(`FAIL ${sc.name}\n  ${problems.join('\n  ')}`); } else console.log(`ok   ${sc.name}`);
  }
  for (const k of Object.keys(TOOL_OF)) if (!fs.existsSync(path.join(UI, 'tools', k + '.js'))) { bad++; console.log(`FAIL missing ui/tools/${k}.js`); }
  if (!only) fs.writeFileSync(path.join(__dirname, 'params.json'), JSON.stringify(out, null, 1) + '\n');
  console.log(bad ? `\n${bad} problem(s)` : '\nall editors ok');
  process.exit(bad ? 1 : 0);
})();
