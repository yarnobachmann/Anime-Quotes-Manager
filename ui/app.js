'use strict';
const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (s) => document.querySelector(s);
const main = $('#main');

/** DOM builder. Text always goes in as text, never as HTML. */
function h(tag, props = {}, ...kids) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue;
    if (k.startsWith('on')) node.addEventListener(k.slice(2), v);
    else if (k in node && k !== 'list') node[k] = v;
    else node.setAttribute(k, v);
  }
  node.append(...kids.flat().filter((c) => c != null && c !== false));
  return node;
}

/** replaceChildren that skips the false and null of a condition, as h() does. */
const fill = (node, ...kids) => node.replaceChildren(...kids.filter((c) => c != null && c !== false && c !== 0));

/* Line icons in the style of Lucide (ISC licence). */
const ICONS = {
  search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4',
  image: 'M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l5-5 8 9M15 9h.01',
  save: 'M12 4v11M7 11l5 5 5-5M5 20h14',
  heart: 'M12 20s-8-5-8-11a4.500 4.500 0 0 1 8-3 4.500 4.500 0 0 1 8 3c0 6-8 11-8 11z',
  trash: 'M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13',
  shuffle: 'M4 6h3l10 12h3M4 18h3l3-4M14 10l3-4h3M18 3l3 3-3 3M18 15l3 3-3 3',
  sun: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM12 3v1M12 20v1M3 12h1M20 12h1M6 6l1 1M17 17l1 1M6 18l1-1M17 7l1-1',
};
function icon(name) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  for (const [k, v] of Object.entries({ viewBox: '0 0 24 24', width: 16, height: 16, fill: 'none', stroke: 'currentColor', 'stroke-width': 1.5, 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': true })) svg.setAttribute(k, v);
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', ICONS[name]);
  svg.append(path);
  return svg;
}

const state = {
  view: 'create',
  info: { dir: '', languages: [] },
  stats: { animes: [] },
  draft: null,      // the quote on the canvas
  picture: null,    // { data, source, isNew, img }
  focus: { x: 0.5, y: 0.3 }, // which part of the picture stays in view
  look: JSON.parse(localStorage.getItem('look') || 'null') || { shape: 'wide', layout: 'on', place: 'bottom', size: 1 },
  tab: 'find',      // where the quote comes from
  find: { character: '', anime: '', results: [], page: 0, end: true },
  art: { character: '', anime: '', results: [], page: 0, run: 0 },
  cache: new Map(), // Animechan allows 100 searches a day, so answers are kept
  filter: { search: '', show: 'all', anime: '' },
  importing: false,
};

/** A fresh artwork search. The run number drops picks that arrive late. */
const newArt = (character = '', anime = '') => ({ character, anime, results: [], page: 0, run: state.art.run + 1 });

const blank = () => ({ id: 0, quote: '', character: '', anime: '', tags: '', favorite: false, status: 'approved', image: null, art: null, source_url: '', raw_ocr: '', ocr_error: '' });
const lang = () => localStorage.getItem('lang') || '';
const thumb = (name) => convertFileSrc(`${state.info.dir}\\thumbs\\${name.split('.')[0]}.jpg`);

let toastTimer;
function toast(message, bad = false) {
  const t = $('#toast');
  t.textContent = message;
  t.className = bad ? 'bad' : '';
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), bad ? 9000 : 3000);
}

function busy(message) {
  const bar = $('#progress');
  bar.textContent = message || '';
  bar.hidden = !message;
}

/** invoke that reports failures to the person and rethrows. */
async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (error) {
    toast(String(error), true);
    throw error;
  }
}

function dialog(...content) {
  const d = $('#dialog');
  d.replaceChildren(...content);
  d.showModal();
  return d;
}

function confirmBox(title, text, action) {
  return new Promise((resolve) => {
    const d = $('#dialog');
    d.returnValue = '';
    d.addEventListener('close', () => resolve(d.returnValue === 'yes'), { once: true });
    dialog(
      h('h2', {}, title),
      h('p', { style: 'margin:8px 0 16px' }, text),
      h('form', { method: 'dialog', className: 'row' },
        h('button', { value: 'no', autofocus: true }, 'Cancel'),
        h('button', { value: 'yes', className: 'danger' }, action)));
  });
}

async function refreshStats() {
  state.stats = await call('stats');
  $('#n-total').textContent = state.stats.total || '';
}

async function go(view) {
  await autosave();
  state.view = view;
  document.querySelectorAll('nav button').forEach((b) =>
    b.setAttribute('aria-current', b.dataset.view === view ? 'page' : 'false'));
  await refreshStats();
  await (view === 'library' ? library() : studio());
}

/* ---------- The picture ---------- */

const SHAPES = { wide: [1920, 1080], square: [1080, 1080], tall: [1080, 1350] };
const SERIF = '"Sitka Display", "Sitka Text", Georgia, serif';
const SANS = '"Segoe UI Variable Display", "Segoe UI", sans-serif';

function wrap(ctx, text, width) {
  const lines = [];
  let line = '';
  for (const word of text.split(/\s+/)) {
    let w = word;
    // Break words (or unspaced scripts) wider than the picture.
    while (w.length > 1 && ctx.measureText(w).width > width) {
      let n = w.length - 1;
      while (n > 1 && ctx.measureText(w.slice(0, n)).width > width) n--;
      if (line) { lines.push(line); line = ''; }
      lines.push(w.slice(0, n));
      w = w.slice(n);
    }
    const next = line ? `${line} ${w}` : w;
    if (line && ctx.measureText(next).width > width) { lines.push(line); line = w; } else line = next;
  }
  if (line) lines.push(line);
  return lines;
}

/** Largest text that fits the box. */
function fit(ctx, text, width, height, start) {
  let size = start;
  let lines;
  for (;;) {
    ctx.font = `${size}px ${SERIF}`;
    lines = wrap(ctx, text, width);
    if (lines.length * size * 1.35 <= height || size <= 18) return { size, lines };
    size -= 2;
  }
}

/** Fills a box with the picture, keeping the focus point in view. */
function cover(ctx, img, x, y, w, hgt) {
  const s = Math.max(w / img.width, hgt / img.height);
  ctx.save();
  ctx.beginPath();
  ctx.rect(x, y, w, hgt);
  ctx.clip();
  ctx.drawImage(img, x - (img.width * s - w) * state.focus.x, y - (img.height * s - hgt) * state.focus.y, img.width * s, img.height * s);
  ctx.restore();
}

function paint(canvas) {
  const { shape, layout, place, size } = state.look;
  const [W, H] = SHAPES[shape];
  canvas.width = W;
  canvas.height = H;
  const ctx = canvas.getContext('2d');
  const d = state.draft;
  const img = state.picture?.img;
  const unit = Math.min(W, H) / 1080;
  const pad = Math.round(80 * unit);
  const below = layout === 'below' && img;
  const text = d.quote.trim();
  const who = [d.character, d.anime].filter(Boolean).join(', ');

  ctx.fillStyle = '#101011';
  ctx.fillRect(0, 0, W, H);
  const artHeight = below ? Math.round(H * 0.6) : H;
  if (img) cover(ctx, img, 0, 0, W, artHeight);

  const boxTop = below ? artHeight : 0;
  const boxHeight = H - boxTop;
  const whoHeight = who ? 72 * unit : 0;
  const room = (below ? boxHeight - pad * 1.2 : H * 0.6) - whoHeight;
  const base = (shape === 'wide' ? 68 : 60) * size * unit;
  const { size: px, lines } = fit(ctx, text || 'Your quote appears here', W - pad * 2 - (shape === 'wide' && !below ? W * 0.14 : 0), room, base);
  const height = lines.length * px * 1.35 + whoHeight;
  const at = below ? 'middle' : img ? place : 'middle';
  const top = at === 'top' ? pad : at === 'middle' ? boxTop + (boxHeight - height) / 2 : H - pad - height;

  // A soft shade behind the words, so they read on any picture.
  if (img && !below && text) {
    const dark = 'rgba(0,0,0,.72)';
    const clear = 'rgba(0,0,0,0)';
    const reach = height + pad * 3;
    let shade;
    if (at === 'bottom') {
      shade = ctx.createLinearGradient(0, H - reach, 0, H);
      shade.addColorStop(0, clear); shade.addColorStop(1, dark);
    } else if (at === 'top') {
      shade = ctx.createLinearGradient(0, 0, 0, reach);
      shade.addColorStop(0, dark); shade.addColorStop(1, clear);
    } else {
      shade = 'rgba(0,0,0,.45)';
    }
    ctx.fillStyle = shade;
    ctx.fillRect(0, 0, W, H);
  }

  // Set like a film subtitle: centred, with a soft edge.
  ctx.textAlign = 'center';
  ctx.textBaseline = 'top';
  ctx.shadowColor = 'rgba(0,0,0,.85)';
  ctx.shadowBlur = img && !below ? 12 * unit : 0;
  ctx.shadowOffsetY = img && !below ? 2 * unit : 0;
  ctx.fillStyle = text ? '#f7f5f0' : '#77777c';
  ctx.font = `${px}px ${SERIF}`;
  let y = top;
  for (const line of lines) { ctx.fillText(line, W / 2, y); y += px * 1.35; }
  if (who) {
    ctx.font = `${Math.round(32 * unit * Math.max(size, 0.9))}px ${SANS}`;
    ctx.fillStyle = '#e8c468';
    ctx.fillText(who, W / 2, y + 24 * unit, W - pad * 2);
  }
  ctx.shadowBlur = 0;
  ctx.shadowOffsetY = 0;
}

let canvas;
function repaint() {
  if (!canvas?.isConnected) return;
  paint(canvas);
  canvas.classList.toggle('movable', !!state.picture);
}

async function usePicture(data, source, isNew) {
  const img = new Image();
  img.src = data;
  await img.decode();
  state.picture = { data, source, isNew, img };
  state.focus = { x: 0.5, y: img.height > img.width ? 0.15 : 0.35 };
}

/* ---------- Draft ---------- */

let dirty = false;
let saveTimer;
/** Edits to a quote that is already saved are written without asking. */
function changed() {
  dirty = true;
  repaint();
  syncActions();
  clearTimeout(saveTimer);
  if (state.draft.id) saveTimer = setTimeout(autosave, 600);
}

async function autosave() {
  clearTimeout(saveTimer);
  const d = state.draft;
  if (!d?.id || !dirty) return;
  dirty = false;
  await call('keep', { quote: d });
  syncActions();
}

/** Writes the picture on the canvas to a quote that is already saved. */
async function storeArt() {
  const d = state.draft;
  const p = state.picture;
  if (!d.id || !p?.isNew) return;
  await call('set_art', { id: d.id, data: p.data.slice(p.data.indexOf(',') + 1), source: p.source });
  p.isNew = false;
  d.art = (await call('get', { id: d.id })).art;
  syncActions();
}

/** Saves the quote and its artwork to the library. It never marks text as checked. */
async function keep() {
  const d = state.draft;
  if (!d.quote.trim()) { toast('Add a quote first', true); return false; }
  clearTimeout(saveTimer);
  d.id = await call('keep', { quote: d });
  await storeArt();
  dirty = false;
  await refreshStats();
  syncActions();
  return true;
}

/** The person has read the text: mark it, then show the next one waiting. */
async function approve() {
  const d = state.draft;
  d.status = 'approved';
  if (!(await keep())) { d.status = 'pending'; return; }
  const waiting = await call('list', { filter: { search: '', status: 'pending', anime: '', favorite: false, sort: '' } });
  if (waiting.length) return open(waiting[0].id);
  toast('All checked');
  renderPanel();
  syncActions();
}

/** Puts a saved quote back on the canvas. */
async function open(id) {
  await autosave();
  const d = await call('get', { id });
  state.draft = d;
  state.picture = null;
  dirty = false;
  if (d.art) await usePicture(await call('image_data', { id, original: false }), d.art_source, false);
  state.art = newArt(d.character, d.anime);
  if (state.view !== 'create') await go('create');
  else await studio();
  // Opening never picks a picture: a saved quote only changes when asked.
  findArt(false, false);
}

/** A new quote from a search or typing. Artwork is chosen for it. */
async function take(found, source) {
  await autosave();
  const keepArt = state.picture && state.draft.character === found.character && state.draft.anime === found.anime;
  state.draft = { ...blank(), quote: found.quote, character: found.character, anime: found.anime, source_url: source };
  if (!keepArt) state.picture = null;
  dirty = true;
  state.art = keepArt ? { ...state.art, loading: false, run: state.art.run + 1 } : newArt(found.character, found.anime);
  renderPanel();
  repaint();
  syncActions();
  if (!keepArt) await findArt(false, true);
}

/* ---------- Artwork ---------- */

async function chooseArt(hit, auto = false) {
  const run = ++state.art.run;
  busy('Getting the picture…');
  try {
    const data = await call('fetch_picture', { url: hit.url });
    if (run !== state.art.run) return; // something newer was picked
    await usePicture(data, hit.page, true);
    dirty = true;
    renderArt();
    repaint();
    syncActions();
    if (!auto) await storeArt();
  } finally {
    busy();
  }
}

/** With `auto`, the first wallpaper that downloads goes straight on the canvas. */
async function findArt(append, auto) {
  const a = state.art;
  const { character, anime } = a;
  if (!character && !anime) return renderArt();
  if (a.loading) return;
  a.loading = true;
  if (append) renderArt();
  const known = new Set(append ? a.results.map((x) => x.url) : []);
  const fresh = (list) => list.filter((x) => !known.has(x.url));
  // The character and the anime are paged apart, so one can carry on after the other runs out.
  let page = append ? a.page : 0;
  let animePage = append ? a.animePage || 0 : 0;
  let found = [];
  try {
    found = fresh(await call('find_art', { character, anime, page: ++page }));
    // Nothing (big) of this character left: offer pictures from the same anime.
    const short = append ? !found.length : !found.some((x) => x.source !== 'AniList');
    if (short && character && anime) {
      found = [...found, ...fresh(await call('find_art', { character: '', anime, page: ++animePage }))];
    }
  } catch {
    a.loading = false;
    if (a === state.art) renderArt();
    return;
  }
  a.loading = false;
  if (a !== state.art) return;
  const before = append ? a.results.length : 0;
  Object.assign(a, { page, animePage, end: !found.length });
  a.results = [...(append ? a.results : []), ...found];
  renderArt();
  if (append) {
    if (!found.length) toast('No more artwork for this search');
    // Bring the first new picture to the top of the list.
    else {
      const grid = $('#art .thumbs');
      grid.scrollTop = grid.children[before].offsetTop - grid.children[0].offsetTop;
    }
  }
  if (auto && !state.picture && a.results.length) {
    const full = a.results.filter((x) => x.source !== 'AniList');
    const first = full.find((x) => x.wide) || full[0] || a.results[0];
    await chooseArt(first, true);
  }
}

function renderArt() {
  const box = $('#art');
  if (!box) return;
  const a = state.art;
  const who = h('input', { type: 'search', id: 'art-character', value: a.character, placeholder: 'Character', 'aria-label': 'Artwork character' });
  const from = h('input', { type: 'search', id: 'art-anime', value: a.anime, placeholder: 'Anime', 'aria-label': 'Artwork anime' });
  const file = h('input', {
    type: 'file', accept: 'image/*', hidden: true,
    onchange: () => {
      const f = file.files[0];
      if (!f) return;
      const reader = new FileReader();
      reader.onload = async () => {
        state.art.run++;
        await usePicture(reader.result, 'your file', true);
        dirty = true;
        renderArt(); repaint(); syncActions();
        await storeArt();
      };
      reader.readAsDataURL(f);
    },
  });
  const d = state.draft;
  const scroll = box.querySelector('.thumbs')?.scrollTop || 0;
  fill(box,
    h('h2', {}, 'Artwork'),
    h('form', {
      className: 'pair', id: 'art-form', onsubmit: (e) => {
        e.preventDefault();
        state.art = newArt(who.value.trim(), from.value.trim());
        renderArt();
        findArt(false, false);
      },
    }, who, from, h('button', { className: 'icon', title: 'Search artwork', 'aria-label': 'Search artwork' }, icon('search'))),
    a.results.length > 0 && h('div', { className: 'thumbs' }, a.results.map((hit) => h('button', {
      title: `${hit.title}, from ${hit.source}. Artwork belongs to its artist`, 'aria-pressed': String(state.picture?.source === hit.page),
      onclick: () => chooseArt(hit),
    }, h('img', { src: hit.thumb, alt: hit.title, loading: 'lazy', referrerPolicy: 'no-referrer' })))),
    h('div', { className: 'links' },
      a.results.length > 0 && !a.end && h('button', { className: 'link', disabled: a.loading, onclick: () => findArt(true, false) }, a.loading ? 'Getting more…' : 'More artwork'),
      h('button', { className: 'link', onclick: () => file.click() }, 'Use my own picture'),
      d.image && h('button', {
        className: 'link',
        onclick: async () => {
          // The original already has words on it, so it is shown as the artwork.
          await usePicture(await call('image_data', { id: d.id, original: true }), 'original', true);
          renderArt(); repaint(); await storeArt();
        },
      }, 'Use the original image'),
      state.picture && h('button', {
        className: 'link',
        onclick: async () => {
          state.art.run++;
          state.picture = null;
          if (d.id && d.art) { await call('remove_art', { id: d.id }); d.art = null; }
          renderArt(); repaint();
        },
      }, 'No picture')),
    file);
  const grid = box.querySelector('.thumbs');
  if (grid) grid.scrollTop = scroll;
}

/* ---------- Where quotes come from ---------- */

function findPane() {
  const f = state.find;
  const who = h('input', { type: 'search', id: 'find-character', value: f.character, placeholder: 'Character', 'aria-label': 'Character' });
  const from = h('input', { type: 'search', id: 'find-anime', value: f.anime, placeholder: 'Anime', 'aria-label': 'Anime' });
  const list = h('div', { className: 'found' });
  const note = (text) => list.replaceChildren(h('p', { className: 'muted' }, text));

  const draw = () => {
    list.replaceChildren(h('p', { className: 'muted' }, `${f.results.length} ${f.results.length === 1 ? 'quote' : 'quotes'}`), ...f.results.map((r) => h('button', {
      type: 'button', 'aria-pressed': String(state.draft.quote === r.quote),
      onclick: (e) => {
        list.querySelectorAll('button').forEach((b) => b.setAttribute('aria-pressed', 'false'));
        e.currentTarget.setAttribute('aria-pressed', 'true');
        take(r, r.source);
      },
    }, r.quote, h('span', {}, [r.character, r.anime].filter(Boolean).join(', ')))));
    if (!f.end) list.append(h('button', { type: 'button', onclick: () => load(true) }, 'More quotes'));
  };

  let loading = false;
  async function load(append) {
    if (loading || !(f.character || f.anime)) return;
    loading = true;
    const next = append ? f.page + 1 : 1;
    if (!append) { f.results = []; note('Searching…'); }
    try {
      const key = `${f.character}|${f.anime}|${next}`.toLowerCase();
      const found = state.cache.get(key) || await call('find_quotes', { character: f.character, anime: f.anime, page: next });
      state.cache.set(key, found);
      f.page = next;
      f.end = !found.more;
      // The two services share some quotes.
      const plain = (r) => r.quote.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
      const known = new Set(f.results.map(plain));
      f.results.push(...found.quotes.filter((r) => !known.has(plain(r))));
      if (f.results.length) draw();
      else note(f.character && f.anime
        ? `No quotes by “${f.character}” in “${f.anime}”. Check the spelling, or try the full name.`
        : `Nothing for “${f.character || f.anime}”. Check the spelling.`);
    } catch {
      if (!append) note('The search did not work. Try again in a moment.');
      else draw();
    } finally {
      loading = false;
    }
  }

  if (f.results.length) draw();

  return [
    h('form', { className: 'pair', id: 'find-form', onsubmit: (e) => { e.preventDefault(); f.character = who.value.trim(); f.anime = from.value.trim(); load(false); } },
      who, from, h('button', { className: 'icon', title: 'Search', 'aria-label': 'Search' }, icon('search'))),
    h('div', { className: 'row' },
      h('span', { className: 'muted grow' }, 'Fill in one or both'),
      h('button', {
        type: 'button',
        onclick: async () => {
          const found = await call('random_quote');
          if (!found.length) return;
          Object.assign(f, { results: found, end: true });
          draw();
          take(found[0], found[0].source);
        },
      }, icon('shuffle'), 'Surprise me')),
    list,
  ];
}

function imagePane() {
  const url = h('input', { type: 'url', placeholder: 'Image address', required: true, 'aria-label': 'Image address' });
  return [
    h('div', { className: 'drop' },
      h('p', {}, 'Drop an image with a quote on it, or paste one with Ctrl+V'),
      h('button', { onclick: async () => importPaths(await call('pick', { folder: false })) }, icon('image'), 'Choose images')),
    h('details', {},
      h('summary', {}, 'Web address, folder or language'),
      h('form', {
        className: 'row', style: 'flex-wrap:nowrap',
        onsubmit: (e) => { e.preventDefault(); runImport(() => call('import_urls', { links: [{ url: url.value }], lang: lang() })); },
      }, url, h('button', {}, 'Read')),
      h('div', { className: 'row', style: 'margin-top:8px' },
        h('button', { onclick: async () => importPaths(await call('pick', { folder: true })) }, 'Read a folder'),
        h('select', { 'aria-label': 'Reading language', onchange: (e) => localStorage.setItem('lang', e.target.value) },
          h('option', { value: '' }, 'English'),
          state.info.languages.map(([tag, name]) => h('option', { value: tag, selected: lang() === tag }, `Windows: ${name}`))))),
  ];
}

/* ---------- The studio ---------- */

let actions;
function syncActions() {
  if (!actions?.isConnected) return;
  const d = state.draft;
  const unsaved = !d.id || state.picture?.isNew;
  const empty = !d.quote.trim();
  const pending = d.status === 'pending';
  const waiting = state.stats.pending > 1 ? `, ${state.stats.pending} waiting` : '';
  fill(actions,
    h('span', { className: 'status' }, pending ? `Check the text${waiting}` : empty ? 'Start with a quote' : unsaved ? 'Not in your library yet' : 'In your library'),
    h('button', { className: 'primary', id: 'save-image', disabled: empty, onclick: saveImage }, icon('save'), 'Save image'),
    (unsaved || pending) && h('button', { id: 'keep', disabled: empty, onclick: async () => { if (pending) await approve(); else if (await keep()) toast('Added to your library'); } },
      pending ? 'Text is right' : 'Add to library'),
    h('button', {
      className: 'icon' + (d.favorite ? ' on' : ''), title: 'Favorite', 'aria-label': 'Favorite', 'aria-pressed': String(d.favorite), disabled: empty,
      onclick: async () => { d.favorite = !d.favorite; dirty = true; await keep(); },
    }, icon('heart')),
    d.id > 0 && h('button', {
      className: 'icon', title: 'Delete', 'aria-label': 'Delete',
      onclick: async () => {
        if (!(await confirmBox('Delete this quote?', 'It is removed from your library, with its stored pictures. Your original files stay.', 'Delete'))) return;
        clearTimeout(saveTimer);
        await call('remove', { ids: [d.id] });
        state.draft = blank();
        state.picture = null;
        state.art = newArt();
        dirty = false;
        await go('library');
      },
    }, icon('trash')));
}

async function saveImage() {
  if (!(await keep())) return;
  const out = document.createElement('canvas');
  paint(out);
  if (await call('save_card', { data: out.toDataURL('image/png').split(',')[1] })) toast('Image saved');
}

function setLook(key, value) {
  state.look[key] = value;
  localStorage.setItem('look', JSON.stringify(state.look));
  renderPanel();
  repaint();
}

function renderPanel() {
  const panel = $('#panel');
  if (!panel) return;
  const scroll = panel.scrollTop;
  const listScroll = panel.querySelector('.found')?.scrollTop || 0;
  const d = state.draft;
  const tab = (value, label) => h('button', { 'aria-pressed': String(state.tab === value), onclick: () => { state.tab = value; renderPanel(); } }, label);
  const field = (key, label, props = {}) => h('label', { className: 'field' }, label,
    h(key === 'quote' ? 'textarea' : 'input', { value: d[key], ...props, oninput: (e) => { d[key] = e.target.value; changed(); } }));
  const seg = (key, options) => h('div', { className: 'seg' }, options.map(([value, label]) =>
    h('button', { 'aria-pressed': String(state.look[key] === value), onclick: () => setLook(key, value) }, label)));

  const source = d.image && h('div', { className: 'source' },
    h('img', {
      src: thumb(d.image), alt: 'Image the text was read from',
      onclick: async () => {
        const picture = await call('image_data', { id: d.id, original: true });
        const box = dialog(h('img', { src: picture, alt: 'Original image' }), h('div', { className: 'row' }, h('span', { className: 'grow' }), h('button', { onclick: () => box.close() }, 'Close')));
      },
    }),
    h('div', {},
      h('p', {}, d.ocr_error ? `Could not read it: ${d.ocr_error}` : d.quote ? 'Read from your image. Click it to compare.' : 'No text found. Type it below.'),
      h('button', {
        className: 'link',
        onclick: async () => {
          await autosave();
          const next = await call('reread', { id: d.id, lang: lang() });
          Object.assign(d, { quote: next.quote, raw_ocr: next.raw_ocr });
          renderPanel(); repaint(); syncActions();
        },
      }, 'Read again')));

  panel.replaceChildren(
    h('section', {},
      h('div', { className: 'seg' }, tab('find', 'Find a quote'), tab('image', 'From image'), tab('type', 'Type')),
      state.tab === 'find' ? findPane() : state.tab === 'image' ? imagePane() : h('button', {
        onclick: async () => { await autosave(); state.draft = blank(); state.picture = null; dirty = false; state.art = newArt(); renderPanel(); repaint(); syncActions(); $('#panel textarea').focus(); },
      }, 'Start a new quote')),
    h('section', {},
      source,
      field('quote', 'Quote', { rows: 4, placeholder: 'Pick one above, or type it here' }),
      h('div', { className: 'two' }, field('character', 'Character'), field('anime', 'Anime')),
      h('details', {},
        h('summary', {}, 'Tags and text tools'),
        field('tags', 'Tags', { placeholder: 'friendship, resolve' }),
        h('button', {
          className: 'link', style: 'margin-top:8px',
          onclick: () => {
            d.quote = d.quote.toLowerCase().replace(/(^|[.!?]\s+)(\p{L})/gu, (m, a, b) => a + b.toUpperCase()).replace(/\bi\b/g, 'I');
            renderPanel(); changed();
          },
        }, 'Fix all capitals'))),
    h('section', { id: 'art' }),
    h('section', {},
      h('h2', {}, 'Look'),
      seg('layout', [['on', 'On the picture'], ['below', 'Under it']]),
      seg('shape', [['wide', 'Wide'], ['square', 'Square'], ['tall', 'Portrait']]),
      state.look.layout === 'on' && seg('place', [['top', 'Top'], ['middle', 'Middle'], ['bottom', 'Bottom']]),
      seg('size', [[0.8, 'Small text'], [1, 'Medium'], [1.3, 'Large']]),
      state.picture && h('p', { className: 'muted' }, 'Drag the picture to move it')));
  renderArt();
  panel.scrollTop = scroll;
  const list = panel.querySelector('.found');
  if (list) list.scrollTop = listScroll;
}

async function studio() {
  state.draft ||= blank();
  canvas = h('canvas', { role: 'img', 'aria-label': 'Preview of your quote picture' });
  let drag = null;
  canvas.addEventListener('pointerdown', (e) => { if (state.picture) { drag = { x: e.clientX, y: e.clientY, from: { ...state.focus } }; canvas.setPointerCapture(e.pointerId); } });
  canvas.addEventListener('pointermove', (e) => {
    if (!drag) return;
    const box = canvas.getBoundingClientRect();
    const clamp = (v) => Math.min(1, Math.max(0, v));
    state.focus = { x: clamp(drag.from.x - (e.clientX - drag.x) / box.width * 2), y: clamp(drag.from.y - (e.clientY - drag.y) / box.height * 2) };
    repaint();
  });
  canvas.addEventListener('pointerup', () => (drag = null));
  actions = h('div', { className: 'actions' });
  main.replaceChildren(h('div', { className: 'studio' },
    h('aside', { className: 'panel', id: 'panel' }),
    h('div', { className: 'stage' }, h('div', { className: 'frame' }, canvas), actions)));
  renderPanel();
  repaint();
  syncActions();
}

/* ---------- Reading quotes from images ---------- */

async function runImport(start) {
  if (state.importing) return toast('Still reading the previous images');
  state.importing = true;
  busy('Reading…');
  try {
    const r = await start();
    if (!r) return;
    await refreshStats();
    if (r.failed.length) toast(r.failed[0], true);
    else if (r.ids.length > 1) toast(`${r.ids.length} images read. The rest are under “To check” in your library.`);
    if (r.ids.length) {
      state.tab = 'image';
      await open(r.ids[0]);
    }
  } finally {
    state.importing = false;
    busy();
  }
}

const importPaths = (paths) => paths.length && runImport(() => call('import_paths', { paths, lang: lang() }));

/* ---------- Library ---------- */

function card(q) {
  const picture = q.art || q.image;
  return h('article', {
    className: 'card', tabIndex: 0, title: 'Open',
    onclick: () => open(q.id),
    onkeydown: (e) => { if (e.key === 'Enter') open(q.id); },
  },
    picture && h('img', { src: thumb(picture), alt: '', loading: 'lazy' }),
    h('div', { className: 'body' },
      h('blockquote', {}, q.quote || 'No text read yet'),
      h('div', { className: 'who' },
        h('span', {}, [q.character, q.anime].filter(Boolean).join(', ') || 'Unattributed'),
        q.status === 'pending' ? h('span', { className: 'check' }, 'Check text') : q.favorite ? h('span', { className: 'check' }, icon('heart')) : null)));
}

async function library() {
  const f = state.filter;
  const wall = h('div');
  const pending = state.stats.pending || 0;
  let latest = 0;
  const load = async () => {
    const run = ++latest;
    const quotes = await call('list', { filter: { search: f.search, anime: f.anime, status: f.show === 'check' ? 'pending' : '', favorite: f.show === 'favorites' } });
    if (run !== latest) return;
    if (quotes.length) wall.replaceChildren(h('div', { className: 'wall' }, quotes.map(card)));
    else wall.replaceChildren(h('div', { className: 'empty' },
      h('p', {}, state.stats.total ? 'No saved quote matches' : 'Quotes you add are kept here'),
      h('button', { className: 'primary', onclick: () => go('create') }, state.stats.total ? 'Create a new one' : 'Create your first')));
  };
  if (f.show === 'check' && !pending) f.show = 'all';
  if (f.anime && !state.stats.animes.some(([a]) => a === f.anime)) f.anime = '';

  const show = h('div', { className: 'seg' });
  const drawShow = () => show.replaceChildren(...[['all', 'All'], pending && ['check', `To check ${pending}`], ['favorites', 'Favorites']].filter(Boolean)
    .map(([value, label]) => h('button', { 'aria-pressed': String(f.show === value), onclick: () => { f.show = value; drawShow(); load(); } }, label)));
  drawShow();

  const menu = h('details', { className: 'menu' },
    h('summary', {}, icon('save'), 'Export'),
    h('div', { className: 'items' },
      [['json', 'JSON'], ['csv', 'Spreadsheet (CSV)'], ['md', 'Markdown'], ['zip', 'Backup with pictures (ZIP)']].map(([format, label]) =>
        h('button', {
          onclick: async () => {
            menu.open = false;
            const path = await call('export_library', { format, scope: f.show === 'favorites' ? 'favorites' : 'all' });
            if (path) toast(`Saved to ${path}`);
          },
        }, label)),
      h('button', {
        onclick: async () => {
          menu.open = false;
          const result = await call('import_legacy');
          if (!result) return;
          toast(`${result[0]} old quotes brought in, ${result[1]} skipped`);
          await go('library');
        },
      }, 'Import from the old app')));

  main.replaceChildren(h('div', { className: 'library' },
    h('h1', {}, 'Library'),
    h('div', { className: 'row' },
      h('input', { type: 'search', id: 'search', placeholder: 'Search your quotes', 'aria-label': 'Search your quotes', value: f.search, oninput: (e) => { f.search = e.target.value; load(); } }),
      show,
      h('select', { 'aria-label': 'Anime', onchange: (e) => { f.anime = e.target.value; load(); } },
        h('option', { value: '' }, 'All anime'),
        state.stats.animes.map(([a, n]) => h('option', { value: a, selected: f.anime === a }, `${a} (${n})`))),
      menu),
    wall));
  await load();
}

/* ---------- Wiring ---------- */

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  localStorage.setItem('theme', theme);
}

document.querySelectorAll('nav button').forEach((b) => b.addEventListener('click', () => go(b.dataset.view)));
$('#theme').append(icon('sun'));
$('#theme').addEventListener('click', () => setTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'));

document.addEventListener('keydown', (e) => {
  if ($('#dialog').open || !e.ctrlKey || state.view !== 'create') return;
  if (e.key === 's') { e.preventDefault(); $('#save-image')?.click(); }
  else if (e.key === 'Enter') { e.preventDefault(); $('#keep')?.click(); }
});

document.addEventListener('paste', (e) => {
  const file = [...e.clipboardData.files].find((f) => f.type.startsWith('image/'));
  if (!file) return;
  e.preventDefault();
  const reader = new FileReader();
  reader.onload = () => runImport(() => call('import_data', { data: reader.result.split(',')[1], name: file.name || 'pasted.png', lang: lang() }));
  reader.readAsDataURL(file);
});

listen('tauri://drag-enter', (e) => { if (e.payload.paths?.length) $('#drop').hidden = false; });
listen('tauri://drag-leave', () => ($('#drop').hidden = true));
listen('tauri://drag-drop', (e) => { $('#drop').hidden = true; importPaths(e.payload.paths); });
listen('progress', ({ payload: p }) => busy(`Reading ${p.done + 1} of ${p.total}: ${p.name}`));

(async () => {
  setTheme(localStorage.getItem('theme') || 'dark');
  state.info = await call('info');
  await go('create');
})();
