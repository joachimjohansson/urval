// Urval, steg 3: granskning. Rutnät (virtualiserat), storbild (S), 100 % (F), märkning och filter.
const { invoke } = window.__TAURI__.core;
const BASE = navigator.userAgent.includes('Windows') ? 'http://fu.localhost' : 'fu://localhost';
let CELL = 200;
try { CELL = Math.min(360, Math.max(120, +(localStorage.getItem('cell') || 200))); } catch { /* standard */ }
const AHEAD = 3, BEHIND = 1;
const RAW = /\.(cr2|cr3|crw|nef|nrw|arw|srf|sr2|raf|orf|rw2|pef|srw|dng|3fr|iiq|x3f|rwl|ori)$/i;
const $ = (id) => document.getElementById(id);
const url = (lvl, id, p) => `${BASE}/${lvl}/${id}?p=${p}`;
const filename = (path) => path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1);

let all = [];             // alla bilder i jobbet, i tidslinjens ordning
let jobVersion = 0, jobOpening = false, trashBusy = false, duplicateBusy = false;
// Börjar på klockan: efter en omladdning (språkbyte) får numren inte börja om under backendens senaste.
let folderRequest = Date.now(), jobActivating = false;
let view = [];            // de som passerar filtret
let cur = 0;              // index i view
let anchor = 0;           // start för Shift-markering
let sel = new Set();      // markerade id:n (rutnät)
let detail = false;
let panelOpen = false;
let mode = 'grid';        // 'grid' | 'loupe'
let zoomed = false;
let dir = 1;              // senaste bläddringsriktning
let cols = 1;
// Mängderna i filtret: tom = alla. Flera val i samma grupp = något av dem.
// `ids`: bara de här bilderna, annars null.
const filt = { flag: new Set(), rating: 0, ratingOp: 'ge', color: new Set(), kind: new Set(), sharp: new Set(), text: '', sort: 'time', ids: null };
const pre = new Map();    // id -> { ready, p: Promise<img> } för storbild
const cells = new Map();  // id -> rutnätscell
let writing = new Set();  // id:n vars metadata väntar på att skrivas till filen

// ---------- hjälp ----------
function toast(msg, ms = 4000, error = false) {
  const t = $('toast');
  t.classList.toggle('error', error);
  t.textContent = msg; t.hidden = false;
  clearTimeout(toast.timer); toast.timer = setTimeout(() => (t.hidden = true), ms);
}

const fail = (msg, ms) => toast(msg, ms, true);

let lastKey = -1e9;
addEventListener('keydown', () => { lastKey = performance.now(); }, true);
const showModal = HTMLDialogElement.prototype.showModal;
HTMLDialogElement.prototype.showModal = function () {
  this.classList.toggle('instant', performance.now() - lastKey < 500);
  showModal.call(this);
};

// Fel som annars bara skulle synas i konsolen (t.ex. i en async-knapp) visas för användaren.
// ResizeObserver-varningen är ofarlig (webbläsaren skjuter bara upp en mätning) och visas inte.
// Användaren får ett vanligt ord och vad som hjälper; tekniken hamnar i konsolen.
const UNEXPECTED = 'Något gick fel. Försök igen, och starta om programmet om det händer på nytt.';
window.addEventListener('error', (e) => { if (/ResizeObserver loop/.test(e.message)) return; console.error(e.message, `rad ${e.lineno}`); fail(UNEXPECTED); });
window.addEventListener('unhandledrejection', (e) => { console.error(e.reason); fail(UNEXPECTED); });

function status() {
  const p = view[cur];
  const marked = targets();
  const selection = mode === 'grid' && sel.size ? ` · ${marked.length} markerad${marked.length === 1 ? '' : 'e'}` : '';
  $('count').textContent = jobVersion ? `${view.length} av ${all.length} bilder${selection}` : 'Inget jobb öppet';
  const current = $('current');
  current.textContent = p
    ? [p.pair?.length ? `${p.name} + ${p.pair.map((n) => n.slice(n.lastIndexOf('.') + 1).toUpperCase()).join(' + ')}` : p.name, `${p.time.slice(0, 19)}${p.estimated ? ' (uppskattad)' : ''}`, p.camera, '★'.repeat(p.rating), p.flag === 'pick' ? 'vald' : p.flag === 'reject' ? 'avvisad' : ''].filter(Boolean).join(' · ')
    : '';
  current.title = current.textContent;
  for (const [id, flag] of [['mark-pick', 'pick'], ['mark-reject', 'reject']]) {
    $(id).disabled = !marked.length || jobOpening;
    $(id).setAttribute('aria-pressed', String(marked.length > 0 && marked.every((photo) => photo.flag === flag)));
  }
  const none = !marked.length || jobOpening;
  const rating = marked.length && marked.every((photo) => photo.rating === marked[0].rating) ? marked[0].rating : -1;
  for (const b of document.querySelectorAll('.mstar')) { b.disabled = none; b.classList.toggle('on', +b.dataset.rate <= rating); }
  for (const b of document.querySelectorAll('.msw')) {
    b.disabled = none;
    b.setAttribute('aria-pressed', String(marked.length > 0 && marked.every((photo) => photo.color === b.dataset.color)));
  }
  document.body.classList.toggle('nojob', !jobVersion);
  $('select-all').disabled = jobOpening || mode !== 'grid' || !view.length;
  $('trash-open').disabled = jobOpening || trashBusy || !all.some((photo) => photo.flag === 'reject');
  if (document.body.classList.contains('cinema')) cineBar();
  $('lr-open').disabled = jobOpening || !all.some((photo) => photo.flag !== 'reject');
  $('duplicates-open').disabled = jobOpening || duplicateBusy || !all.length;
  $('menu-preview').disabled = jobOpening || !view.length || mode === 'loupe';
  $('menu-grid').disabled = mode === 'grid' && !detail;
  $('menu-detail').disabled = jobOpening || !view.length || detail;
  $('active-file').textContent = p ? filename(p.name) : '';
  $('active-file').title = p?.name ?? '';
  for (const id of ['grid', 'loupe', 'detail']) {
    const button = $('view-' + id);
    button.disabled = jobOpening || (id !== 'grid' && !view.length);
    button.setAttribute('aria-pressed', String(id === (detail ? 'detail' : mode)));
  }
  if (mode === 'loupe' && !cinema) { followCurrent(); renderGrid(); }
  window.externalSync?.();
  const loading = jobOpening && !!jobVersion && !view.length;
  $('empty').hidden = !loading && (view.length > 0 || !jobVersion);
  $('empty-message').textContent = loading ? 'Öppnar mappen… Mappar med många bilder och undermappar kan ta en stund.'
    : all.length ? 'Inga bilder matchar filtret.' : 'Den öppnade mappen innehåller inga bilder som kan visas.';
  $('empty-reset').hidden = loading || !all.length;
  $('welcome').hidden = !!jobVersion;
  $('welcome-import').disabled = jobOpening;
  schedulePanel();
}

// ---------- filter ----------
function passes(p) {
  if (filt.ids && !filt.ids.has(p.id)) return false;
  if (filt.flag.size && !filt.flag.has(p.flag || 'none')) return false;
  if (filt.rating) {
    const r = p.rating, n = filt.rating;
    if (filt.ratingOp === 'ge' ? r < n : filt.ratingOp === 'eq' ? r !== n : r > n) return false;
  }
  if (filt.color.size && !filt.color.has(p.color || 'none')) return false;
  if (filt.kind.size && !filt.kind.has(isVideo(p) ? 'video' : 'photo')) return false;
  if (filt.sharp.size && !(p.sharp && filt.sharp.has(p.sharp.flagged ? 'flagged' : 'ok'))) return false;
  if (!filt.text) return true;
  const hay = `${p.name} ${p.camera} ${p.caption} ${p.keywords} ${p.creator}`.toLowerCase();
  return filt.text.split(/\s+/).every((w) => hay.includes(w));
}

// Sorteringen utgår från tidslinjens ordning (all), så lika värden står i tidsordning.
// Precis som filtret tillämpas den när den ändras, inte när en bild märks, så att bilden inte flyttar sig under markören.
function sorted(v) {
  const t = new Map(all.map((p, i) => [p.id, i]));
  const by = {
    'time-desc': (a, b) => t.get(b.id) - t.get(a.id),
    name: (a, b) => a.name.localeCompare(b.name, 'sv', { numeric: true }),
    rating: (a, b) => b.rating - a.rating,
    camera: (a, b) => a.camera.localeCompare(b.camera, 'sv'),
  }[filt.sort];
  return by ? v.sort((a, b) => by(a, b) || t.get(a.id) - t.get(b.id)) : v;
}

// Filtret tillämpas när det ändras, inte när en bild märks: en bild man just avvisat ska inte försvinna under markören.
function applyFilter() {
  const keep = view[cur]?.id;
  view = sorted(all.filter(passes));
  const ids = new Set(view.map((p) => p.id));
  sel = new Set([...sel].filter((id) => ids.has(id)));
  const i = view.findIndex((p) => p.id === keep);
  cur = i >= 0 ? i : Math.min(cur, Math.max(0, view.length - 1));
  for (const el of cells.values()) el.remove();
  cells.clear();
  layout();
  show();
  status();
}

// ---------- rutnät ----------
const grid = $('grid'), spacer = $('spacer');

let cellW = CELL, cellH = CELL;
function layout() {
  if (!grid.clientWidth || !grid.clientHeight) return;
  const strip = mode === 'loupe';
  cols = strip ? Math.max(1, view.length) : detail ? (grid.clientWidth >= 280 ? 2 : 1) : Math.max(1, Math.floor(grid.clientWidth / CELL));
  cellW = strip ? Math.round(grid.clientHeight * 1.24) : Math.floor(grid.clientWidth / cols);
  cellH = strip ? grid.clientHeight : Math.round(cellW * .72) + 32;
  grid.style.setProperty('--cell', cellW + 'px');
  grid.style.setProperty('--cell-height', cellH + 'px');
  spacer.style.width = strip ? view.length * cellW + 'px' : '';
  spacer.style.height = Math.ceil(view.length / cols) * cellH + 'px';
  if (strip) followCurrent();
  renderGrid();
}

// Information på miniatyrerna, som i Lightroom: 0 ingen, 1 filnamn, 2 filnamn och detaljer. I i rutnätet växlar.
let gridInfo = 1;
try { gridInfo = Math.min(2, Math.max(0, +(localStorage.getItem('grid-info') ?? 1))); } catch { /* standard */ }
grid.dataset.info = gridInfo;
function cycleGridInfo() {
  gridInfo = (gridInfo + 1) % 3;
  grid.dataset.info = gridInfo;
  try { localStorage.setItem('grid-info', gridInfo); } catch { /* bara den här gången */ }
  toast(['Ingen information på miniatyrerna', 'Filnamn på miniatyrerna', 'Filnamn och detaljer på miniatyrerna'][gridInfo]);
}
const ext = (name) => name.slice(name.lastIndexOf('.') + 1).toUpperCase();
const dimensions = (p) => (p.width > 0 && p.height > 0 ? `${p.width}×${p.height}` : '');

function paint(el, p, i) {
  el.classList.toggle('cur', i === cur);
  el.classList.toggle('sel', sel.has(p.id));
  el.classList.toggle('reject', p.flag === 'reject');
  el.classList.toggle('writing', writing.has(p.id));
  el.id = `cell-${p.id}`;
  el.setAttribute('role', 'option');
  el.setAttribute('aria-selected', String(sel.has(p.id)));
  el.setAttribute('aria-label', [p.name, p.flag === 'pick' ? 'vald' : p.flag === 'reject' ? 'avvisad' : '', p.rating ? `${p.rating} ${p.rating > 1 ? 'stjärnor' : 'stjärna'}` : '', COLOR_NAME[p.color] ?? ''].filter(Boolean).join(' · '));
  if (i === cur) grid.setAttribute('aria-activedescendant', el.id);
  const label = el.children[2];
  label.textContent = filename(p.name);
  label.title = p.name;
  // Datum och tid, kamera, filtyper och storlek: det som skiljer dubbletter åt (nyast, störst).
  const lines = [
    [`${p.time.slice(0, 16)}${p.estimated ? ' ~' : ''}`, p.camera].filter(Boolean).join(' · '),
    [[ext(p.name), ...(p.pair ?? []).map(ext)].join(' + '), dimensions(p)].filter(Boolean).join(' · '),
  ];
  el.children[1].replaceChildren(...lines.map((text) => Object.assign(document.createElement('span'), { textContent: text })));
  const b = el.lastChild;
  b.hidden = mode === 'loupe' && !p.rating && !p.flag && !p.color && !p.sharp?.flagged && !p.conflicts?.length && !isVideo(p);
  b.className = `badge ${p.color}`;
  const clash = (p.conflicts ?? []).map((f) => (FIELD_NAMES[f] ?? f).toLowerCase()).join(', ');
  // Stjärnor överst till vänster, flagga och varningar överst till höger; filnamnet ligger längst ner.
  const side = (cls, parts) => Object.assign(document.createElement('span'), { className: cls, textContent: parts.filter(Boolean).join(' ') });
  b.replaceChildren(
    side('left', [isVideo(p) && `▶ ${fmtDur(p.duration_ms)}`, '★'.repeat(p.rating)]),
    side('right', [clash && `⚠ olika ${clash}`, p.sharp?.flagged && 'oskarp?', p.flag === 'pick' && '⚑', p.flag === 'reject' && '✕']),
  );
  b.title = clash ? `Urval och bildens XMP-fil har olika värden för ${clash}. Markera bilden och välj i panelen till höger vilket värde som ska gälla.`
    : p.sharp?.flagged ? `Skärpa att granska (${p.sharp.confidence} säkerhet): ${p.sharp.note}` : '';
}

function renderGrid() {
  if (!grid.clientWidth || !grid.clientHeight) return;
  const strip = mode === 'loupe';
  const offset = strip ? grid.scrollLeft : grid.scrollTop;
  const span = strip ? grid.clientWidth : grid.clientHeight;
  const size = strip ? cellW : cellH;
  const perLine = strip ? 1 : cols;
  const start = Math.max(0, Math.floor(offset / size) - 2) * perLine;
  const end = Math.min(view.length, (Math.ceil((offset + span) / size) + 2) * perLine);
  const want = new Set();
  for (let i = start; i < end; i++) {
    const p = view[i];
    want.add(p.id);
    let el = cells.get(p.id);
    if (!el) {
      el = document.createElement('div');
      el.className = 'cell';
      const img = new Image();
      img.src = url('t', p.id, 2);
      img.alt = p.name;
      img.draggable = false;
      el.append(img, Object.assign(document.createElement('div'), { className: 'info' }), Object.assign(document.createElement('div'), { className: 'filename' }), document.createElement('div'));
      spacer.append(el);
      cells.set(p.id, el);
    }
    el.dataset.i = i;
    el.style.width = `${cellW}px`;
    el.style.transform = `translate(${(i % cols) * cellW}px, ${Math.floor(i / cols) * cellH}px)`;
    paint(el, p, i);
  }
  for (const [id, el] of cells) if (!want.has(id)) { el.remove(); cells.delete(id); }
}

// Filmremsan följer bara när aktuell bild eller cellbredd ändras, så att man kan rulla bort utan att den hoppar tillbaka.
let followed = '';
function followCurrent() {
  const key = `${view[cur]?.id}:${cur}:${cellW}`;
  if (key === followed) return;
  followed = key;
  ensureVisible();
}

function ensureVisible() {
  if (mode === 'loupe') {
    const left = cur * cellW;
    if (left < grid.scrollLeft) grid.scrollLeft = left;
    else if (left + cellW > grid.scrollLeft + grid.clientWidth) grid.scrollLeft = left + cellW - grid.clientWidth;
    return;
  }
  const top = Math.floor(cur / cols) * cellH;
  if (top < grid.scrollTop) grid.scrollTop = top;
  else if (top + cellH > grid.scrollTop + grid.clientHeight) grid.scrollTop = top + cellH - grid.clientHeight;
}

grid.addEventListener('wheel', (e) => {
  if (mode !== 'loupe' || !e.deltaY || e.ctrlKey || e.shiftKey) return;
  e.preventDefault();
  grid.scrollLeft += e.deltaY * (e.deltaMode ? 30 : 1);
}, { passive: false });

let scrollPending = false;
grid.addEventListener('scroll', () => {
  if (scrollPending) return;
  scrollPending = true;
  requestAnimationFrame(() => { scrollPending = false; renderGrid(); });
});
new ResizeObserver(() => layout()).observe(grid);

grid.addEventListener('mousedown', (e) => {
  const el = e.target.closest('.cell');
  if (!el) return;
  const i = +el.dataset.i, id = view[i].id;
  if (mode === 'loupe') {
    two = null;
    zoomed = false;
    cur = anchor = i;
    sel = new Set([id]);
    show(); status();
    return;
  }
  // Högerklick på en markerad bild behåller markeringen, så att snabbmenyn gäller alla markerade.
  if (e.button === 2 && sel.has(id)) { cur = i; renderGrid(); status(); return; }
  if (e.ctrlKey || e.metaKey) { sel.has(id) ? sel.delete(id) : sel.add(id); anchor = i; }
  else if (e.shiftKey) selectRange(anchor, i);
  else { sel = new Set([id]); anchor = i; }
  cur = i;
  renderGrid(); status(); show();
});
grid.addEventListener('dblclick', (e) => { if (e.target.closest('.cell')) openPreview(); });

function selectRange(a, b) {
  const [lo, hi] = a < b ? [a, b] : [b, a];
  sel = new Set(view.slice(lo, hi + 1).map((p) => p.id));
}

// ---------- storbild ----------
function load(id, prio) {
  let e = pre.get(id);
  if (!e) {
    const img = new Image();
    img.decoding = 'async';
    img.src = url('s', id, prio);
    e = { ready: false, p: img.decode().then(() => img) };
    e.p.then(() => (e.ready = true), () => pre.delete(id));
    pre.set(id, e);
  }
  return e;
}

async function show() {
  window.externalSync?.();
  const p = view[cur];
  $('badge').className = '';
  $('sharp-region').hidden = true;
  if (!p) { $('stage').replaceChildren(); $('badge').textContent = ''; return; }
  const near = [];
  for (let k = 1; k <= AHEAD; k++) if (view[cur + dir * k]) near.push(view[cur + dir * k]);
  for (let k = 1; k <= BEHIND; k++) if (view[cur - dir * k]) near.push(view[cur - dir * k]);
  invoke('focus', { current: p.id, neighbors: near.map((n) => n.id) });
  const e = load(p.id, 0);
  near.forEach((n) => load(n.id, 1));
  const keep = new Set([p.id, ...near.map((n) => n.id), ...(two?.ids ?? [])]);
  for (const id of pre.keys()) if (!keep.has(id)) pre.delete(id);
  if (two) return showTwo(p);
  if (isVideo(p) && mode === 'loupe') return showVideo(p);
  let img;
  try { img = await e.p; } catch {
    if (view[cur]?.id === p.id && !zoomed) { $('stage').replaceChildren(); $('badge').textContent = 'Ingen förhandsvisning för den här filen'; }
    return;
  }
  if (view[cur]?.id !== p.id || zoomed) return;
  $('stage').replaceChildren(img);
  $('badge').textContent = isVideo(p) ? `Video · ${fmtDur(p.duration_ms)} · Mellanslag förstorar och spelar` : p.sharp?.flagged ? `Skärpa att granska (${p.sharp.confidence} säkerhet): ${p.sharp.note}. Streckad ruta = skarpaste regionen.` : '';
  showRegion();
}

/// Den skarpaste regionen i en flaggad bild, som en streckad ruta över bilden i storbild.
function showRegion() {
  const box = $('sharp-region'), p = view[cur], img = $('stage').querySelector(':scope > img');
  if (!p?.sharp?.flagged || !img || zoomed) { box.hidden = true; return; }
  const r = img.getBoundingClientRect(), base = $('loupe').getBoundingClientRect(), [x, y, w, h] = p.sharp.region;
  Object.assign(box.style, { left: `${r.left - base.left + x * r.width}px`, top: `${r.top - base.top + y * r.height}px`, width: `${w * r.width}px`, height: `${h * r.height}px` });
  box.hidden = false;
}
new ResizeObserver(() => showRegion()).observe($('loupe'));

// ---------- video (steg 7) ----------
const VIDEO = /\.(mp4|mov|m4v|mts|m2ts|avi|mxf|mkv|webm|3gp)$/i;
const isVideo = (p) => !!p && (p.duration_ms > 0 || VIDEO.test(p.name));
const fmtDur = (ms) => { const s = Math.round(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
const asset = (path) => window.__TAURI__.core.convertFileSrc(path);

/// Spelar originalet; misslyckas det (kodek eller container som WebView inte klarar) skapas en H.264-kopia.
async function showVideo(p) {
  const v = document.createElement('video');
  Object.assign(v, { controls: true, preload: 'metadata', poster: url('s', p.id, 0) });
  $('stage').replaceChildren(v);
  $('badge').textContent = `Video · ${fmtDur(p.duration_ms)} · ${p.codec || 'okänd kodek'}`;
  let triedProxy = false;
  v.addEventListener('error', async () => {
    if (triedProxy || view[cur]?.id !== p.id) {
      if (view[cur]?.id === p.id) $('badge').textContent = `Klippet kan inte spelas upp (${v.error?.message || 'okänt fel'})`;
      return;
    }
    triedProxy = true;
    $('badge').textContent = `${p.codec || 'Formatet'} kan inte spelas direkt – skapar uppspelningskopia …`;
    try {
      const src = await invoke('video_src', { id: p.id, proxy: true });
      if (view[cur]?.id !== p.id) return;
      v.src = asset(src);
      $('badge').textContent = `Uppspelningskopia (H.264) · ${fmtDur(p.duration_ms)} · originalet är ${p.codec}`;
    } catch (err) {
      $('badge').textContent = `Ingen uppspelning: ${err}`;
    }
  });
  try { v.src = asset(await invoke('video_src', { id: p.id, proxy: false })); } catch (err) { $('badge').textContent = String(err); }
}

/// Kodekmatrisen: provar att faktiskt spela varje fil (avkodad bildruta och tid som går), sparar rapporten och avslutar.
async function runMatrix(dir) {
  setMode('loupe');
  const results = [];
  for (const f of await invoke('matrix_files', { dir })) {
    const v = document.createElement('video');
    Object.assign(v, { muted: true, preload: 'auto' });
    $('stage').replaceChildren(v);
    $('badge').textContent = f;
    const r = await new Promise((res) => {
      const t = setTimeout(() => res({ ok: false, why: 'tidsgräns' }), 10000);
      v.addEventListener('loadeddata', () => {
        v.play().then(() => setTimeout(() => { clearTimeout(t); res({ ok: v.videoWidth > 0 && v.currentTime > 0, w: v.videoWidth, h: v.videoHeight, t: v.currentTime }); }, 800),
          (err) => { clearTimeout(t); res({ ok: false, why: `play: ${err}` }); });
      }, { once: true });
      v.addEventListener('error', () => { clearTimeout(t); res({ ok: false, why: `${v.error?.code ?? ''} ${v.error?.message ?? ''}`.trim() }); }, { once: true });
      v.src = asset(f);
    });
    results.push({ file: f.split(/[\\/]/).pop(), ...r });
  }
  await invoke('save_report', { json: JSON.stringify({ kind: 'video-matrix', when: new Date().toISOString(), ua: navigator.userAgent, results }, null, 2) });
  await invoke('quit');
}

async function toggleZoom() {
  const p = view[cur];
  if (mode !== 'loupe' || !p || isVideo(p) || two) return; // shortcut: ingen 100 % i jämförelsen
  zoomed = !zoomed;
  showRegion();
  status();
  if (!zoomed) { fulls.clear(); show(); return; }
  await zoomIn({ x: 0.5, y: 0.5 });
}

// Den punkt i bilden (andel av bredd och höjd) som ligger mitt i den inzoomade vyn.
function zoomCenter() {
  const box = $('stage').querySelector('.zoom');
  return box ? { x: (box.scrollLeft + box.clientWidth / 2) / box.scrollWidth, y: (box.scrollTop + box.clientHeight / 2) / box.scrollHeight } : { x: 0.5, y: 0.5 };
}

// 100 % för aktuell bild, med `rel` (andel av bilden) mitt i vyn. Den förra bilden ligger kvar tills den här är laddad.
// Bygger den inzoomade vyn med `img` i bredden `cssWidth` och `rel` (andel av bilden) mitt i vyn.
function zoomBox(img, cssWidth, rel) {
  img.style.width = `${cssWidth}px`;
  img.draggable = false; // webbläsarens egen bilddragning skulle annars ta över musen
  const box = document.createElement('div');
  box.className = 'zoom';
  box.append(img);
  $('stage').replaceChildren(box);
  box.scrollLeft = rel.x * box.scrollWidth - box.clientWidth / 2;
  box.scrollTop = rel.y * box.scrollHeight - box.clientHeight / 2;
}

// 100 %-bilderna hämtas och avkodas även för grannarna, så att bildbytet inzoomat går direkt. Att göra en 100 %
// av en DNG med JPEG XL-förhandsvisning tar över en sekund.
const fulls = new Map();
function loadFull(id, prio) {
  let e = fulls.get(id);
  if (!e) {
    const blob = fetch(url('f', id, prio)).then((r) => r.blob());
    const done = blob.then(async (b) => {
      // Kärnan märker RAW-avkodade bilder (L2) med en JPEG-kommentar i början; se RAW_MARK i core/src/preview.rs.
      const fromRaw = new TextDecoder('latin1').decode(await b.slice(0, 32).arrayBuffer()).includes('Urval L2 RAW');
      const img = new Image();
      img.src = URL.createObjectURL(b);
      try { await img.decode(); } finally { URL.revokeObjectURL(img.src); } // bilden är avkodad; blobben behövs inte mer
      return { img, fromRaw };
    });
    e = { blob, done };
    done.catch(() => fulls.delete(id));
    fulls.set(id, e);
  }
  return e;
}
// Nästa och föregående bild; fler skulle kosta runt 100 MB minne styck.
function prefetchFull() {
  const near = [view[cur + dir], view[cur - dir]].filter((n) => n && !isVideo(n));
  const keep = new Set([view[cur].id, ...near.map((n) => n.id)]);
  for (const id of fulls.keys()) if (!keep.has(id)) fulls.delete(id);
  near.forEach((n) => loadFull(n.id, 1));
  // Längre fram i bläddringsriktningen görs bara filen klar i cachen, så att man hinner före även när man bläddrar fort.
  for (let k = 2; k <= AHEAD; k++) { const n = view[cur + dir * k]; if (n && !isVideo(n)) fetch(url('f', n.id, 1)).catch(() => {}); }
}

async function zoomIn(rel) {
  const p = view[cur];
  $('badge').className = '';
  $('badge').textContent = RAW.test(p.name) ? 'Laddar full upplösning (RAW-avkodning kan ta några sekunder)…' : 'Laddar full upplösning…';
  let img, fromRaw = false, preview = false;
  try {
    const { blob: full, done } = loadFull(p.id, 0);
    // RAW som behöver avkodas: dröjer full upplösning visas förhandsvisningen direkt i 100 %-storlek (oskarp) och byts
    // när den avkodade bilden är klar. Ligger den redan i cachen kommer den inom en bildruta och då hoppas det över.
    const hint = RAW.test(p.name) ? invoke('zoom_hint', { id: p.id }).catch(() => null) : Promise.resolve(null);
    const quick = await Promise.race([full.then(() => true, () => true), new Promise((r) => setTimeout(() => r(false), 150))]);
    if (!quick) {
      const long = await hint;
      const screen = long && (await load(p.id, 0).p.catch(() => null));
      if (screen && zoomed && view[cur]?.id === p.id) {
        const ph = screen.cloneNode();
        zoomBox(ph, (screen.naturalWidth * long) / Math.max(screen.naturalWidth, screen.naturalHeight) / devicePixelRatio, rel);
        $('badge').textContent = 'Förhandsvisning · avkodar RAW för 100 % …';
        preview = true;
      }
    }
    ({ img, fromRaw } = await done);
  } catch { if (zoomed) $('badge').textContent = 'Ingen förhandsvisning i full upplösning'; return; }
  if (!zoomed || view[cur]?.id !== p.id) return;
  // Har man dragit i förhandsvisningen under tiden behålls det stället.
  zoomBox(img, img.naturalWidth / devicePixelRatio, preview ? zoomCenter() : rel); // 100 % = en bildpunkt per skärmpunkt
  prefetchFull();
  $('badge').textContent = '100 %';
  $('badge').className = 'pct'; // i ren helskärm döljs rutan och procenten står i raden med märkningen
  status();
}

function setMode(m) {
  // Det rena helskärmsläget döljer rutnätet, så det måste lämnas först.
  if (m !== 'loupe' && cinema) { cinema.mode = 'loupe'; exitCinema(); }
  const wasDetail = detail;
  if (mode === 'loupe' && m !== 'loupe' && view[cur] && sel.size <= 1) {
    sel = new Set([view[cur].id]);
    anchor = cur;
  }
  detail = m === 'detail';
  mode = detail ? 'grid' : m;
  document.body.classList.toggle('detail', detail);
  document.body.classList.toggle('expanded', mode === 'loupe');
  if (detail !== wasDetail) {
    const visible = detail || (!cinema && localStorage.getItem('panel') === '1');
    if (visible !== panelOpen) togglePanel(false);
    folded.right = !detail && localStorage.getItem('hide-right') === '1';
  }
  applyFold();
  zoomed = false;
  two = null;
  if (mode === 'grid') { pre.clear(); fulls.clear(); }
  layout();
  ensureVisible();
  renderGrid();
  grid.focus({ preventScroll: true });
  show();
  status();
}

// ---------- navigering och märkning ----------
function move(d, extend) {
  // I storbild går bläddringen runt (sista → första); i rutnätet stannar den vid kanten.
  const n = mode === 'loupe' && Math.abs(d) === 1 ? (cur + d + view.length) % view.length : Math.max(0, Math.min(view.length - 1, cur + d));
  if (n === cur || !view.length) return;
  dir = Math.sign(d);
  cur = n;
  if (mode === 'grid') {
    if (extend) selectRange(anchor, cur);
    else { sel = new Set([view[cur].id]); anchor = cur; }
    ensureVisible();
    renderGrid();
    show();
  } else {
    // Inzoomat stannar inzoomat på samma ställe i nästa bild (utom video).
    const rel = zoomCenter(), keep = zoomed && !isVideo(view[cur]);
    zoomed = keep;
    show();
    if (keep) zoomIn(rel);
  }
  status();
}

// Ångra gäller märkningen (flagga, betyg, färg). Posterna gäller bara jobbet de gjordes i.
const undone = [], redone = [];
const marksOf = (list) => ({ version: jobVersion, items: list.map(({ id, rating, color, flag }) => ({ id, rating, color, flag })) });
const saveMarks = (ids, { rating = null, color = null, flag = null }) => invoke('set_marks', { ids, rating, color, flag });
async function stepMarks(from, to, done) {
  if (jobOpening || trashBusy) return;
  const entry = from.pop();
  const items = entry?.version === jobVersion ? entry.items.map((m) => [all.find((p) => p.id === m.id), m]).filter(([p]) => p) : [];
  if (!items.length) return toast(from === undone ? 'Inget att ångra' : 'Inget att göra om');
  to.push(marksOf(items.map(([p]) => p)));
  const groups = new Map(); // set_marks tar ett värde för alla id:n, så lika värden skickas tillsammans
  for (const [p, { id, rating, color, flag }] of items) {
    Object.assign(p, { rating, color, flag });
    writing.add(id);
    const key = JSON.stringify({ rating, color, flag });
    groups.set(key, [...(groups.get(key) ?? []), id]);
  }
  renderGrid(); status();
  if (two) show();
  try {
    for (const [key, ids] of groups) await saveMarks(ids, JSON.parse(key));
    toast(done);
  } catch (e) { fail(`Märkningen sparades inte: ${e}`); await refreshPhotos(); }
}
// Skift tillsammans med en märkningstangent går vidare till nästa bild, som i Lightroom.
const markKey = (change) => (e) => { mark({ ...change() }); if (e?.shiftKey) move(1, false); };

async function mark(change) {
  const marked = targets();
  if (!marked.length || jobOpening || trashBusy) return;
  if ('color' in change && marked.every((p) => p.color === change.color)) change.color = ''; // samma färg igen tar bort den
  const before = marked.map((p) => ({ ...p }));
  const entry = marksOf(before);
  undone.push(entry); redone.length = 0;
  if (undone.length > 100) undone.shift();
  for (const p of marked) { Object.assign(p, change); writing.add(p.id); }
  renderGrid(); status();
  if (two) show(); // jämförelsens bildtexter visar märkningen
  try {
    await saveMarks(marked.map((p) => p.id), change);
  } catch (e) {
    if (undone.at(-1) === entry) undone.pop();
    marked.forEach((p, k) => Object.assign(p, before[k]));
    renderGrid(); status();
    fail(`Märkningen sparades inte: ${e}`);
  }
}

// ---------- kortkommandon ----------
// Egna val sparas i localStorage 'keys' som { åtgärd: ['Ctrl+1', …] }.
// `when` begränsar en åtgärd till rutnätet eller storbilden, så att samma tangent kan betyda olika saker där.
const COLOR_ORDER = ['red', 'yellow', 'green', 'blue', 'purple'];
const COLOR_NAME = { red: 'röd', yellow: 'gul', green: 'grön', blue: 'blå', purple: 'lila' };
const selectWhere = (f) => { sel = new Set(view.filter(f).map((p) => p.id)); renderGrid(); status(); };
// Växlar en flagga: har alla berörda bilder den redan tas den bort, annars sätts den.
const toggleFlag = (flag) => mark({ flag: targets().every((p) => p.flag === flag) ? '' : flag });
const ACTIONS = [
  { id: 'next', group: 'Bläddra och visa', label: 'Nästa bild (Skift utökar markeringen)', keys: ['ArrowRight'], run: (e) => move(1, e.shiftKey) },
  { id: 'prev', group: 'Bläddra och visa', label: 'Föregående bild', keys: ['ArrowLeft'], run: (e) => move(-1, e.shiftKey) },
  { id: 'down', group: 'Bläddra och visa', label: 'Raden under', keys: ['ArrowDown'], when: 'grid', run: (e) => move(cols, e.shiftKey) },
  { id: 'up', group: 'Bläddra och visa', label: 'Raden över', keys: ['ArrowUp'], when: 'grid', run: (e) => move(-cols, e.shiftKey) },
  { id: 'first', group: 'Bläddra och visa', label: 'Första bilden', keys: ['Home'], run: (e) => move(-cur, e.shiftKey) },
  { id: 'last', group: 'Bläddra och visa', label: 'Sista bilden', keys: ['End'], run: (e) => move(view.length - 1 - cur, e.shiftKey) },
  { id: 'preview', group: 'Bläddra och visa', label: 'Visa bilden stort (två markerade: jämför dem)', keys: ['E', 'Space', 'Enter', 'Z'], when: 'grid', run: openPreview },
  { id: 'grid-view', group: 'Bläddra och visa', label: 'Visa rutnätet', keys: ['G'], run: () => setMode('grid') },
  { id: 'detail', group: 'Bläddra och visa', label: 'Detaljvy', keys: ['Shift+D'], run: () => { if (view.length && !jobOpening) setMode('detail'); } },
  { id: 'close', group: 'Bläddra och visa', label: 'Tillbaka (ur 100 %, sedan till rutnätet)', keys: ['Escape'], when: 'loupe', run: () => (zoomed ? toggleZoom() : cinema ? exitCinema() : setMode('grid')) },
  { id: 'zoom', group: 'Bläddra och visa', label: '100 % av och på (dra med musen för att flytta)', keys: ['Z', 'Space'], when: 'loupe', run: () => (isVideo(view[cur]) ? playPause() : toggleZoom()) },
  { id: 'zoomin', group: 'Bläddra och visa', label: 'Zooma in till 100 %', keys: ['+', 'Ctrl++'], when: 'loupe', run: () => zoomed || toggleZoom() },
  { id: 'zoomout', group: 'Bläddra och visa', label: 'Zooma ut', keys: ['-', 'Ctrl+-'], when: 'loupe', run: () => zoomed && toggleZoom() },
  { id: 'bigger', group: 'Bläddra och visa', label: 'Större miniatyrer', keys: ['+', '='], when: 'grid', run: () => resizeCells(20) },
  { id: 'smaller', group: 'Bläddra och visa', label: 'Mindre miniatyrer', keys: ['-'], when: 'grid', run: () => resizeCells(-20) },
  { id: 'two-port', group: 'Bläddra och visa', label: 'Jämför två bilder, bredvid varandra', keys: ['C'], run: () => { if (mode === 'grid') openPreview(); twoUp('row'); } },
  { id: 'two-land', group: 'Bläddra och visa', label: 'Jämför två bilder, ovanför varandra', keys: ['V'], when: 'loupe', run: () => twoUp('column') },
  { id: 'one-up', group: 'Bläddra och visa', label: 'En bild', keys: ['E', 'O'], when: 'loupe', run: () => { if (two) { two = null; show(); } } },
  { id: 'pane', group: 'Bläddra och visa', label: 'Byt aktiv bild i jämförelsen', keys: ['Tab'], when: 'loupe', run: switchPane },
  { id: 'swap', group: 'Bläddra och visa', label: 'Byt plats på bilderna i jämförelsen', keys: ['ArrowDown'], when: 'loupe', run: () => { if (two) { two.ids.reverse(); two.active ^= 1; show(); } } },
  { id: 'play', group: 'Bläddra och visa', label: 'Spela eller pausa video', keys: ['A'], when: 'loupe', run: playPause },
  { id: 'fullscreen', group: 'Bläddra och visa', label: 'Helskärm av och på', keys: ['F'], run: toggleFullscreen },
  { id: 'panels', group: 'Bläddra och visa', label: 'Visa eller dölj sidopanelerna', keys: ['Tab'], run: togglePanels },
  { id: 'panel-left', group: 'Bläddra och visa', label: 'Visa eller dölj mappar och filter', keys: ['F7'], run: () => toggleSide('left') },
  { id: 'panel-right', group: 'Bläddra och visa', label: 'Visa eller dölj metadata', keys: ['F8'], run: () => toggleSide('right') },

  { id: 'tag-on', group: 'Märkning', label: 'Välj', keys: ['P'], run: markKey(() => ({ flag: 'pick' })) },
  { id: 'reject', group: 'Märkning', label: 'Avvisa', keys: ['X'], run: markKey(() => ({ flag: 'reject' })) },
  { id: 'tag-off', group: 'Märkning', label: 'Ta bort flaggan', keys: ['U'], run: markKey(() => ({ flag: '' })) },
  { id: 'tag', group: 'Märkning', label: 'Välj av och på (tagga)', keys: ['`'], run: () => toggleFlag('pick') },
  ...[0, 1, 2, 3, 4, 5].map((n) => ({ id: `rate${n}`, group: 'Märkning', label: n ? `${n} ${n > 1 ? 'stjärnor' : 'stjärna'}` : 'Ta bort betyget', keys: [`${n}`, `Alt+${n}`], run: markKey(() => ({ rating: n })) })),
  { id: 'rate-down', group: 'Märkning', label: 'Ett betyg lägre', keys: ['['], run: () => view[cur] && mark({ rating: Math.max(0, view[cur].rating - 1) }) },
  { id: 'rate-up', group: 'Märkning', label: 'Ett betyg högre', keys: [']'], run: () => view[cur] && mark({ rating: Math.min(5, view[cur].rating + 1) }) },
  ...COLOR_ORDER.map((c, k) => ({ id: `color${k + 1}`, group: 'Märkning', label: `Färg ${COLOR_NAME[c]}`, keys: [k < 4 ? `${6 + k}` : 'Ctrl+5'], run: markKey(() => ({ color: c })) })),
  { id: 'color0', group: 'Märkning', label: 'Ta bort färgen', keys: ['Ctrl+0'], run: () => mark({ color: '' }) },
  { id: 'undo', group: 'Märkning', label: 'Ångra märkningen', keys: ['Ctrl+Z'], run: () => stepMarks(undone, redone, 'Märkningen är ångrad') },
  { id: 'redo', group: 'Märkning', label: 'Gör om märkningen', keys: ['Ctrl+Y', 'Ctrl+Shift+Z'], run: () => stepMarks(redone, undone, 'Märkningen är gjord igen') },

  { id: 'sel-all', group: 'Markera', label: 'Markera alla visade bilder', keys: ['Ctrl+A'], when: 'grid', run: () => $('select-all').click() },
  { id: 'sel-none', group: 'Markera', label: 'Avmarkera alla', keys: ['Ctrl+D'], when: 'grid', run: () => selectWhere(() => false) },
  { id: 'sel-invert', group: 'Markera', label: 'Invertera markeringen', keys: ['Ctrl+Shift+O'], when: 'grid', run: () => selectWhere((p) => !sel.has(p.id)) },
  { id: 'sel-tagged', group: 'Markera', label: 'Markera valda', keys: ['Ctrl+Alt+A'], when: 'grid', run: () => selectWhere((p) => p.flag === 'pick') },
  { id: 'sel-add', group: 'Markera', label: 'Lägg till bilden i markeringen', keys: ['W'], run: () => { if (view[cur]) { sel.add(view[cur].id); renderGrid(); status(); } } },
  { id: 'sel-remove', group: 'Markera', label: 'Ta bort bilden ur markeringen', keys: ['/', 'D'], run: () => { if (view[cur]) { sel.delete(view[cur].id); renderGrid(); status(); } } },
  { id: 'trash', group: 'Markera', label: 'Flytta avvisade bilder till Papperskorgen', keys: ['Ctrl+Backspace', 'Delete'], run: () => $('trash-open').click() },
  ...COLOR_ORDER.map((c, k) => ({ id: `sel-color${k + 1}`, group: 'Markera', label: `Markera färg ${COLOR_NAME[c]}`, keys: [`Ctrl+Shift+${k + 1}`], when: 'grid', run: () => selectWhere((p) => p.color === c) })),
  ...[1, 2, 3, 4, 5].map((n) => ({ id: `sel-rate${n}`, group: 'Markera', label: `Markera ${n} ${n > 1 ? 'stjärnor' : 'stjärna'}`, keys: [`Alt+Shift+${n}`], when: 'grid', run: () => selectWhere((p) => p.rating === n) })),
  { id: 'sel-rated', group: 'Markera', label: 'Markera alla med betyg', keys: ['Alt+Shift+6'], when: 'grid', run: () => selectWhere((p) => p.rating > 0) },
  { id: 'sel-unrated', group: 'Markera', label: 'Markera alla utan betyg', keys: ['Alt+Shift+0'], when: 'grid', run: () => selectWhere((p) => !p.rating) },

  // Före Metadata i listan: I i rutnätet växlar informationen, I i storbilden öppnar metadatapanelen.
  { id: 'grid-info', group: 'Visa', label: 'Information på miniatyrerna: filnamn, mer, ingen', keys: ['J', 'I'], when: 'grid', run: () => cycleGridInfo() },
  { id: 'view-all', group: 'Visa', label: 'Visa alla (filter av)', keys: ['Ctrl+L'], run: () => resetFilters() },
  { id: 'view-sel', group: 'Visa', label: 'Visa bara de markerade', keys: ['Shift+F2'], run: () => sel.size && changeFilter(() => { filt.ids = new Set(sel); }) },
  { id: 'view-tagged', group: 'Visa', label: 'Visa valda', keys: ['F3'], run: () => changeFilter(() => { filt.flag = new Set(['pick']); }) },
  { id: 'view-untagged', group: 'Visa', label: 'Visa ej valda', keys: ['F4'], run: () => changeFilter(() => { filt.flag = new Set(['none', 'reject']); }) },
  { id: 'refresh', group: 'Visa', label: 'Läs om mappen', keys: ['F5'], run: () => $('dir').value && openJob($('dir').value, { keepPlace: true }) },

  { id: 'meta', group: 'Verktyg', label: 'Metadata', keys: ['I', 'Shift+I'], run: () => togglePanel() },
  { id: 'keywords', group: 'Verktyg', label: 'Nyckelord', keys: ['Ctrl+K'], run: () => showKeywords() },
  { id: 'rename', group: 'Verktyg', label: 'Byt namn', keys: ['F2'], when: 'grid', run: () => openRename() },
  { id: 'reveal', group: 'Verktyg', label: 'Visa i Utforskaren', keys: ['Ctrl+R'], run: () => targets().length && CTX.reveal() },
  { id: 'export', group: 'Verktyg', label: 'Exportera och skicka', keys: ['Ctrl+Shift+E'], run: () => $('exp-open').click() },
  { id: 'open', group: 'Verktyg', label: 'Öppna mapp', keys: ['Ctrl+O'], run: () => $('browse').click() },
  { id: 'import', group: 'Verktyg', label: 'Importera bilder', keys: ['Ctrl+Shift+I'], run: () => $('import-open').click() },
  { id: 'search', group: 'Verktyg', label: 'Sök', keys: ['Ctrl+F'], run: () => { if (mode !== 'grid') setMode('grid'); $('search').focus(); } },
  { id: 'replace', group: 'Verktyg', label: 'Sök och ersätt i texterna', keys: ['Ctrl+Shift+F'], run: () => openReplace() },
  { id: 'live', group: 'Verktyg', label: 'Live från kameran', keys: ['Ctrl+Alt+G'], run: () => liveOpen() },
  { id: 'codes', group: 'Verktyg', label: 'Kodersättningar', keys: ['Ctrl+Alt+C'], run: () => openSettings('codes') },
  { id: 'settings', group: 'Verktyg', label: 'Inställningar', keys: ['Ctrl+,'], run: () => openSettings() },
  { id: 'quit', group: 'Verktyg', label: 'Avsluta Urval', keys: ['Ctrl+Q'], run: () => quitApp() },
  { id: 'help', group: 'Verktyg', label: 'Hjälp och kortkommandon', keys: ['F1', 'Ctrl+/', '?'], run: () => openHelp() },
  { id: 'report', hidden: true, keys: ['F9'], run: () => saveReport() },
];
function playPause() { const v = $('stage').querySelector('video'); if (v) v.paused ? v.play() : v.pause(); }
function resizeCells(step) {
  const range = $('zoom-range');
  range.value = +range.value + step;
  range.dispatchEvent(new Event('input'));
}
// Tab döljer och visar båda sidopanelerna, som i Lightroom.
function togglePanels() {
  if (detail || mode === 'loupe') return toggleSide('right');
  const left = narrow.matches ? document.body.classList.contains('show-left') : !folded.left;
  const hide = left || (!folded.right && panelOpen);
  if (left === hide) toggleSide('left');
  if (hide === (panelOpen && !folded.right)) toggleSide('right');
}

function keymap() {
  let custom = {};
  try { custom = JSON.parse(localStorage.getItem('keys') || '{}'); } catch { /* trasig lagring: standard */ }
  return ACTIONS.map((a) => ({ ...a, keys: custom[a.id] ?? a.keys }));
}
let KEYS = keymap();
// Tangentnamnen som de visas: piltecken och svenska ord (översätts som övrig text).
const KEY_TEXT = { ArrowLeft: '←', ArrowRight: '→', ArrowUp: '↑', ArrowDown: '↓', Escape: 'Esc', Space: 'Mellanslag', Backspace: 'Backsteg', Shift: 'Skift' };
const keyLabel = (k) => k.split(/(?<!\+)\+(?=.)/).map((part) => (window.trText ?? String)(KEY_TEXT[part] ?? part)).join('+');
const shortcut = (id) => keyLabel(KEYS.find((a) => a.id === id).keys[0] ?? '');
function updateShortcutLabels() {
  for (const b of document.querySelectorAll('[data-shortcut]')) {
    const key = shortcut(b.dataset.shortcut);
    const label = b.dataset.label ?? b.textContent;
    b.title = key ? `${label} (${key})` : label;
    if (b.closest('.menu-items')) b.dataset.key = key;
  }
}
updateShortcutLabels();

/// Tangenten som text, t.ex. `Ctrl+Shift+1`, `Alt+3`, `T`, `Space`, `+`. Siffror läses från tangentens plats, så att
/// Skift+1 blir `Shift+1` och inte `!`. Skift skrivs inte för tecken som kräver Skift på tangentbordet (`?`, `*`).
function keyName(e) {
  // AltGr (t.ex. [ och ] på svenskt tangentbord) räknas inte som Ctrl+Alt.
  if (e.getModifierState('AltGraph') && /^[^a-zåäö0-9]$/i.test(e.key)) return e.key;
  let k = e.key;
  if (/^(Digit|Numpad)\d$/.test(e.code)) k = e.code.slice(-1);
  else if (k === ' ') k = 'Space';
  else if (k.length === 1) k = k.toUpperCase();
  const shift = e.shiftKey && (k.length > 1 || /^[A-Z0-9]$/.test(k));
  return [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', shift && 'Shift', k].filter(Boolean).join('+');
}
const actionFor = (name) => KEYS.find((a) => a.keys.includes(name) && (!a.when || a.when === mode) && (a.id !== 'pane' || two) && (a.id !== 'swap' || two));

document.addEventListener('keydown', (e) => {
  const tag = e.target.tagName;
  if (document.querySelector('dialog[open]')) return; // dialogen sköter sina egna tangenter, Esc stänger den
  if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') {
    if (e.key === 'Enter' && e.target.id === 'dir') { openJob(e.target.value); e.target.blur(); }
    if (e.key === 'Escape') e.target.blur();
    return;
  }
  if ((tag === 'BUTTON' || tag === 'SUMMARY' || tag === 'VIDEO') && (e.key === 'Enter' || e.key === ' ')) return;
  // Skift+Tab och Tab från en kontroll flyttar fokus som vanligt; Tab från rutnätet eller bilden är ett kommando.
  if (e.key === 'Tab' && (e.shiftKey || (e.target !== document.body && e.target !== grid && !e.target.closest('#loupe')))) return;
  if (['Control', 'Alt', 'Shift', 'Meta'].includes(e.key)) return;
  const name = keyName(e);
  // Skift med en tangent som inte har en egen Skift-åtgärd (t.ex. pilarna) betyder "utöka markeringen".
  const a = actionFor(name) ?? (e.shiftKey ? actionFor(name.replace('Shift+', '')) : undefined);
  if (!a) return;
  e.preventDefault();
  a.run(e);
});

// Hjälpens tabell visar de gällande tangenterna, och där ändras de.
// De vanligaste tangenterna först; hela listan ligger under en egen rubrik.
const COMMON_KEYS = ['next', 'preview', 'close', 'tag-on', 'reject', 'rate1', 'color1', 'zoom', 'sel-all', 'view-all', 'rename', 'export', 'search', 'help'];
const KEY_MODE = { grid: 'i rutnätet', loupe: 'i stor bild' };
function keyRow(t, a) {
  const r = t.insertRow();
  const keys = el('th', 'kbd', a.keys.map(keyLabel).join(', ') || '–');
  const change = el('button', 'link', 'Ändra');
  change.type = 'button';
  change.onclick = () => recordKey(a, keys);
  const label = el('td', '', a.label);
  if (KEY_MODE[a.when]) label.append(' ', el('span', 'muted', KEY_MODE[a.when])); // samma tangent kan betyda olika saker i rutnätet och i stor bild
  r.append(keys, label);
  r.insertCell().append(change);
}
function renderKeys() {
  const top = $('keys-top'), t = $('keys-table');
  top.replaceChildren();
  t.replaceChildren();
  for (const id of COMMON_KEYS) { const a = KEYS.find((k) => k.id === id); if (a) keyRow(top, a); }
  let group = '';
  for (const a of KEYS.filter((a) => !a.hidden)) {
    if (a.group !== group) {
      group = a.group;
      const th = el('th', 'grp', group);
      th.colSpan = 3;
      t.insertRow().append(th);
    }
    keyRow(t, a);
  }
}
function saveKeys(custom) {
  localStorage.setItem('keys', JSON.stringify(custom));
  KEYS = keymap();
  updateShortcutLabels();
  renderKeys();
}
/// Väntar på nästa tangent och ger den åt åtgärden. Används tangenten redan i samma läge tas den bort där.
function recordKey(a, cell) {
  cell.textContent = 'Tryck tangenten … (Esc avbryter, Backsteg tar bort)';
  const onKey = (e) => {
    if (['Control', 'Alt', 'Shift', 'Meta'].includes(e.key)) return;
    e.preventDefault(); e.stopPropagation();
    window.removeEventListener('keydown', onKey, true);
    let custom = {};
    try { custom = JSON.parse(localStorage.getItem('keys') || '{}'); } catch { /* börja om */ }
    if (e.key === 'Escape') return renderKeys();
    if (e.key === 'Backspace') { custom[a.id] = []; return saveKeys(custom); }
    const name = keyName(e);
    for (const o of KEYS) {
      if (o.id !== a.id && o.keys.includes(name) && (!o.when || !a.when || o.when === a.when)) {
        custom[o.id] = o.keys.filter((k) => k !== name);
        toast(`${name} gällde ${o.label.toLowerCase()}; där är den borttagen.`);
      }
    }
    custom[a.id] = [name];
    saveKeys(custom);
  };
  window.addEventListener('keydown', onKey, true);
}
$('keys-reset').onclick = () => { localStorage.removeItem('keys'); KEYS = keymap(); updateShortcutLabels(); renderKeys(); toast('Standardkommandona är återställda.'); };

// F växlar i tre steg: vanligt fönster, helskärm, och "ren" helskärm med bara bilden och en rad med märkningen.
// I i det rena läget visar eller döljer panelen med metadata över bilden.
const COLOR_NAMES = { red: 'röd', yellow: 'gul', green: 'grön', blue: 'blå', purple: 'lila' };
let cinema = null; // { mode, panel } från före det rena läget
async function toggleFullscreen() {
  const w = window.__TAURI__.window?.getCurrentWindow?.();
  if (!w) return;
  if (cinema) { exitCinema(); await w.setFullscreen(false); }
  else if (await w.isFullscreen()) enterCinema();
  else await w.setFullscreen(true);
}
function enterCinema() {
  if (cinema || !view.length || jobOpening) return;
  cinema = { mode: detail ? 'detail' : mode, panel: panelOpen };
  if (panelOpen) togglePanel();
  if (mode !== 'loupe') setMode('loupe');
  document.body.classList.add('cinema');
  restorePanelPlace();
  cineBar();
  layout();
}
function exitCinema() {
  if (!cinema) return;
  const was = cinema;
  cinema = null;
  document.body.classList.remove('cinema');
  $('panel').style.cssText = '';
  if (was.mode !== 'loupe') setMode(was.mode);
  if (was.panel !== panelOpen) togglePanel(false);
  layout();
}
function placePanel(x, y) {
  const panel = $('panel'), width = panel.offsetWidth || 280;
  const left = Math.max(0, Math.min(x, innerWidth - width)), top = Math.max(0, Math.min(y, innerHeight - 60));
  Object.assign(panel.style, { left: `${left}px`, top: `${top}px`, right: 'auto', maxHeight: `${innerHeight - top - 8}px` });
}
function restorePanelPlace() {
  try { const at = JSON.parse(localStorage.getItem('cinema-panel')); if (at) placePanel(at.x, at.y); } catch { /* standardplatsen */ }
}
{
  const panel = $('panel');
  let grab = null;
  panel.addEventListener('pointerdown', (e) => {
    // Fält, knappar och filens metadata (som man kan vilja kopiera) fungerar som vanligt.
    if (!cinema || e.button || e.target.closest('input, textarea, select, button, summary, label, a, code, #meta')) return;
    const r = panel.getBoundingClientRect();
    grab = { x: e.clientX - r.left, y: e.clientY - r.top };
    panel.setPointerCapture(e.pointerId);
    e.preventDefault();
  });
  panel.addEventListener('pointermove', (e) => { if (grab) placePanel(e.clientX - grab.x, e.clientY - grab.y); });
  for (const type of ['pointerup', 'pointercancel']) panel.addEventListener(type, () => {
    if (!grab) return;
    grab = null;
    try { localStorage.setItem('cinema-panel', JSON.stringify({ x: parseFloat(panel.style.left), y: parseFloat(panel.style.top) })); } catch { /* bara den här gången */ }
  });
  addEventListener('resize', () => { if (cinema) restorePanelPlace(); });
}
function cineBar() {
  const p = view[cur], bar = $('cine-bar');
  if (!p) { bar.replaceChildren(); return; }
  const part = (text, cls = '') => el('span', cls, text);
  bar.replaceChildren(...[
    part(p.name, 'name'),
    p.rating ? part('★'.repeat(p.rating), 'stars') : null,
    p.color ? part(`● ${COLOR_NAMES[p.color] ?? p.color}`, `dot ${p.color}`) : null,
    p.flag === 'pick' ? part('⚑ vald', 'pick') : p.flag === 'reject' ? part('✕ avvisad', 'reject') : null,
    p.conflicts?.length ? part('⚠ konflikt', 'warn') : null,
    p.sharp?.flagged ? part('oskarp?', 'warn') : null,
    zoomed ? part('100 %', 'count') : null,
    part(`${cur + 1} / ${view.length}`, 'count'),
  ].filter(Boolean));
}

// ---------- två bilder (som Photo Mechanics 2-up) ----------
// `two.ids` är bilderna i ordning på skärmen; `two.active` är den som pilarna och märkningen gäller (= view[cur]).
let two = null;
function openPreview() {
  if (!view.length) return;
  const pair = sel.size === 2 ? view.filter((p) => sel.has(p.id)) : [];
  setMode('loupe');
  if (pair.length === 2) {
    cur = view.indexOf(pair[0]);
    two = { ids: pair.map((p) => p.id), active: 0, dir: 'row' };
    show(); status();
  }
}
function twoUp(dirn) {
  if (mode !== 'loupe' || view.length < 2) return;
  if (zoomed) toggleZoom();
  if (!two) two = { ids: [view[cur].id, view[(cur + 1) % view.length].id], active: 0, dir: dirn };
  two.dir = dirn;
  show();
}
function switchPane() {
  if (!two) return;
  two.active ^= 1;
  const i = view.findIndex((p) => p.id === two.ids[two.active]);
  if (i >= 0) cur = i;
  show(); status();
}
async function showTwo(p) {
  two.ids[two.active] = p.id;
  const items = two.ids.map((id) => all.find((q) => q.id === id));
  const imgs = await Promise.all(items.map((q) => (q && !isVideo(q) ? load(q.id, 0).p.catch(() => null) : null)));
  if (!two || view[cur]?.id !== p.id || mode !== 'loupe') return;
  const box = el('div', `two ${two.dir}`);
  items.forEach((q, k) => {
    const pane = el('div', k === two.active ? 'pane active' : 'pane');
    if (imgs[k]) pane.append(imgs[k].cloneNode());
    if (q) pane.append(el('span', 'cap', [q.name, '★'.repeat(q.rating), q.flag === 'pick' ? 'vald' : q.flag === 'reject' ? 'avvisad' : ''].filter(Boolean).join(' · ')));
    pane.onclick = () => k !== two.active && switchPane();
    box.append(pane);
  });
  $('stage').replaceChildren(box);
  $('badge').textContent = ['Jämförelse', ...[['pane', 'byter aktiv bild'], ['swap', 'byter plats'], ['one-up', 'visar en bild']]
    .map(([id, label]) => shortcut(id) && `${shortcut(id)} ${label}`).filter(Boolean)].join(' · ');
}

// ---------- menyer och mappar ----------
const appMenu = $('app-menu');
function closeMenus(keep) {
  for (const menu of appMenu.querySelectorAll('details[open]')) {
    if (menu !== keep) menu.open = false;
  }
}
appMenu.addEventListener('click', (e) => {
  const menu = e.target.closest('details');
  if (e.target.closest('summary')) closeMenus(menu);
  const button = e.target.closest('button');
  if (button && menu) {
    if (menu.contains(document.activeElement)) menu.querySelector('summary').focus();
    menu.open = false;
  }
});
appMenu.addEventListener('keydown', (e) => {
  const menu = e.target.closest('details');
  if (!menu || e.altKey || e.ctrlKey || e.shiftKey || e.metaKey) return;
  if (e.key === 'Escape' && menu.open) {
    menu.querySelector('summary').focus();
    menu.open = false;
  } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) {
    if (!menu.open && ['Home', 'End'].includes(e.key)) return;
    closeMenus(menu);
    menu.open = true;
    const buttons = [...menu.querySelectorAll('button:not(:disabled)')];
    const current = buttons.indexOf(document.activeElement);
    const last = buttons.length - 1;
    const next = e.key === 'Home' ? 0 : e.key === 'End' ? last
      : e.key === 'ArrowDown' ? (current + 1) % buttons.length : current <= 0 ? last : current - 1;
    buttons[next]?.focus();
  } else return;
  e.preventDefault();
  e.stopPropagation();
});
document.addEventListener('pointerdown', (e) => { if (!appMenu.contains(e.target)) closeMenus(); });
document.addEventListener('focusin', (e) => closeMenus(e.target.closest('#app-menu details')));

function readRecentFolders() {
  try {
    const saved = JSON.parse(localStorage.getItem('recent-folders') || '[]');
    return Array.isArray(saved) ? saved.filter((path) => typeof path === 'string' && path.trim()).slice(0, 8) : [];
  } catch { return []; }
}
let recentFolders = readRecentFolders();
function renderRecentFolders() {
  $('recent-folders').replaceChildren(...(recentFolders.length ? recentFolders.map((path) => {
    const button = el('button', 'recent-folder');
    button.append(el('span', '', filename(path.replace(/[\\/]+$/, '')) || path), el('small', '', path));
    button.title = path;
    button.onclick = () => openJob(path);
    return button;
  }) : [el('p', 'menu-empty', 'Inga senaste mappar')]));
}
function renderTreeRecent() {
  const box = $('tree-recent');
  box.hidden = !recentFolders.length;
  box.replaceChildren(el('h3', 'pane-title', 'Senaste'), ...recentFolders.slice(0, 4).map((path) => {
    const b = el('button', 'recent-row', filename(path.replace(/[\\/]+$/, '')) || path);
    b.type = 'button';
    b.title = path;
    b.onclick = () => openJob(path);
    return b;
  }));
}
renderRecentFolders();
renderTreeRecent();

// ---------- sidopaneler som fälls in och ut ----------
const folded = { left: false, right: false };
try { for (const side of Object.keys(folded)) folded[side] = localStorage.getItem(`hide-${side}`) === '1'; } catch { /* standard */ }
const narrow = matchMedia('(max-width: 900px)');
narrow.addEventListener('change', () => applyFold());
function applyFold() {
  for (const side of Object.keys(folded)) {
    if (side === 'left') $('toggle-left').hidden = detail || mode === 'loupe';
    document.body.classList.toggle(`hide-${side}`, folded[side]);
    const shown = side === 'left' && narrow.matches ? document.body.classList.contains('show-left') : !folded[side] && (side !== 'right' || panelOpen);
    $(`toggle-${side}`).setAttribute('aria-pressed', String(shown));
  }
}
function toggleSide(side) {
  // Högerspalten är metadatapanelen: är den avstängd ska knappen slå på den, inte fälla in tomrum.
  if (side === 'left' && (detail || mode === 'loupe')) {
    setMode('grid');
    if (narrow.matches) document.body.classList.add('show-left');
    folded.left = false;
    applyFold();
    return;
  }
  if (side === 'right') {
    const reveal = folded.right && panelOpen;
    folded.right = false;
    if (!detail) localStorage.setItem('hide-right', '0');
    return reveal ? applyFold() : togglePanel();
  }
  if (side === 'left' && narrow.matches) { document.body.classList.toggle('show-left'); folded.left = false; return applyFold(); }
  folded[side] = !folded[side];
  try { localStorage.setItem(`hide-${side}`, folded[side] ? 1 : 0); } catch { /* bara den här gången */ }
  applyFold();
}
for (const side of ['left', 'right']) {
  $(`toggle-${side}`).onclick = (e) => { toggleSide(side); e.currentTarget.blur(); };
  if ($(`menu-${side}`)) $(`menu-${side}`).onclick = () => toggleSide(side);
}
applyFold();

// ---------- mappträd, brödsmulor och kolumner ----------
const normPath = (p) => p.replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
const treeNodes = new Map(); // normaliserad sökväg -> { wrap, row, kids, path, depth, loaded }

function treeNode(entry, depth) {
  const wrap = el('div', 'tnode'), row = el('div', 'node'), kids = el('div', 'kids');
  const caret = el('span', 'caret');
  row.style.setProperty('--d', depth);
  row.title = entry.path;
  row.setAttribute('role', 'treeitem');
  row.append(caret, el('span', 'name', entry.name));
  kids.hidden = true;
  wrap.append(row, kids);
  const node = { wrap, row, kids, path: entry.path, depth, loaded: false };
  treeNodes.set(normPath(entry.path), node);
  caret.onclick = (e) => { e.stopPropagation(); toggleNode(node); };
  row.onclick = () => openJob(entry.path);
  row.ondblclick = () => toggleNode(node);
  return node;
}

async function toggleNode(node, open = node.kids.hidden) {
  if (open && !node.loaded) {
    node.loaded = true;
    node.row.classList.add('busy');
    try {
      const dirs = await invoke('list_dirs', { path: node.path });
      node.kids.replaceChildren(...dirs.map((d) => treeNode(d, node.depth + 1).wrap));
      if (!dirs.length) node.row.classList.add('leaf');
    } catch { node.row.classList.add('leaf'); } // en mapp utan åtkomst visas utan pil
    node.row.classList.remove('busy');
  }
  node.kids.hidden = !open;
  node.wrap.classList.toggle('open', open);
}

// Trädet är en genväg; sökvägsfältet fungerar även om diskarna inte kan listas.
const treeReady = invoke('list_dirs', { path: null })
  .then((roots) => $('tree').replaceChildren(...roots.map((d) => treeNode(d, 0).wrap)))
  .catch(() => {});

let revealing = 0;
async function revealInTree(path) {
  const mine = ++revealing;
  await treeReady;
  document.querySelector('.node.on')?.classList.remove('on');
  const parts = path.replace(/\//g, '\\').replace(/\\+$/, '').split('\\');
  let acc = '';
  for (let i = 0; i < parts.length; i++) {
    acc = i === 0 ? `${parts[0]}\\` : `${acc.replace(/\\$/, '')}\\${parts[i]}`;
    const node = treeNodes.get(normPath(acc));
    if (!node || mine !== revealing) return;
    if (i < parts.length - 1) await toggleNode(node, true);
    else { node.row.classList.add('on'); node.row.scrollIntoView({ block: 'nearest' }); }
  }
}

function renderCrumbs(path) {
  const bar = $('crumbs'), parts = path.replace(/\//g, '\\').replace(/\\+$/, '').split('\\');
  bar.hidden = !/^[A-Za-z]:$/.test(parts[0]); // nätverkssökvägar visas bara i sökvägsfältet
  if (bar.hidden) return;
  const crumb = (i, text) => {
    const target = i ? parts.slice(0, i + 1).join('\\') : `${parts[0]}\\`, b = el('button', '', text);
    b.type = 'button';
    b.title = target;
    b.onclick = () => openCrumbMenu(b, target);
    return b;
  };
  // Långa sökvägar visas som enhet, … och de tre sista mapparna.
  const first = Math.max(1, parts.length - 3);
  const shown = [crumb(0, parts[0]), ...(first > 1 ? [crumb(first - 1, '…')] : []), ...parts.slice(first).map((part, i) => crumb(first + i, part))];
  bar.replaceChildren(...shown.flatMap((b, i) => i ? [el('span', 'sep', '›'), b] : [b]));
}
// Klick på en mapp i sökvägsraden visar dess undermappar, som i Utforskaren.
const crumbMenu = el('div', 'name-hits crumb-menu');
crumbMenu.popover = 'auto';
document.body.append(crumbMenu);
crumbMenu.addEventListener('keydown', (e) => {
  const items = [...crumbMenu.querySelectorAll('button')], i = items.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    items[(i + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length].focus();
  }
  e.stopPropagation(); // rutnätets tangenter gäller inte medan menyn är öppen
});
async function openCrumbMenu(button, target) {
  const item = (text, path) => {
    const b = el('button', '', text);
    b.type = 'button';
    b.onclick = () => { crumbMenu.hidePopover(); openJob(path); };
    return b;
  };
  let dirs = [], note = null;
  try {
    dirs = await invoke('list_dirs', { path: target });
    if (!dirs.length) note = el('p', 'muted', 'Inga undermappar');
  } catch (e) {
    note = el('p', 'muted');
    note.append('Mappen kunde inte läsas.', el('br'), String(e));
  }
  const here = normPath($('dir').title);
  const rows = dirs.map((d) => {
    const b = item(d.name, d.path), p = normPath(d.path);
    if (here === p || here.startsWith(`${p}\\`)) b.setAttribute('aria-current', 'true');
    return b;
  });
  crumbMenu.replaceChildren(item('Öppna den här mappen', target), note ?? el('hr'), ...rows);
  crumbMenu.showPopover();
  const r = button.getBoundingClientRect();
  crumbMenu.style.left = `${Math.max(4, Math.min(r.left, innerWidth - crumbMenu.offsetWidth - 8))}px`;
  crumbMenu.style.top = `${r.bottom + 4}px`;
  (crumbMenu.querySelector('[aria-current]') ?? crumbMenu.querySelector('button')).focus();
}
// Klick bredvid mapparna i sökvägsraden öppnar sökvägsfältet.
$('crumbs').onclick = (e) => { if (!e.target.closest('button')) $('dir').select(); };
// En övergiven inmatning får inte ligga kvar dold: F5 och ↻ läser fältet.
$('dir').addEventListener('blur', () => { if ($('dir').title) $('dir').value = $('dir').title; });

// Bredden på metadatapanelen: dra i skiljelinjen eller använd pilarna när den har fokus.
{
  const split = $('split'), root = document.documentElement;
  const setWidth = (w) => {
    w = Math.round(Math.min(Math.max(240, w), Math.max(240, innerWidth - 560)));
    root.style.setProperty('--right', `${w}px`);
    try { localStorage.setItem('panel-width', w); } catch { /* bara den här gången */ }
  };
  setWidth(+localStorage.getItem('panel-width') || 300);
  split.addEventListener('pointerdown', (e) => { split.setPointerCapture(e.pointerId); split.classList.add('drag'); });
  split.addEventListener('pointermove', (e) => { if (split.hasPointerCapture(e.pointerId)) setWidth(innerWidth - e.clientX); });
  split.addEventListener('pointerup', () => split.classList.remove('drag'));
  split.addEventListener('keydown', (e) => {
    const step = { ArrowLeft: 24, ArrowRight: -24 }[e.key];
    if (!step) return;
    e.preventDefault();
    e.stopPropagation(); // pilarna ska inte bläddra bland bilderna
    setWidth($('right').getBoundingClientRect().width + step);
  });
}

// Miniatyrstorlek: reglaget i statusraden.
{
  const range = $('zoom-range');
  range.value = CELL;
  range.addEventListener('input', () => {
    CELL = +range.value;
    try { localStorage.setItem('cell', CELL); } catch { /* bara den här gången */ }
    layout();
    ensureVisible();
  });
  range.addEventListener('change', () => range.blur()); // pilarna ska tillbaka till rutnätet
}

async function openJob(d, { resetView = false, keepPlace = false } = {}) {
  d = d.trim();
  if (!d || jobActivating || trashBusy || await pendingMetadata()) return false;
  const requestId = ++folderRequest;
  jobOpening = true;
  $('folder-cancel').disabled = false;
  folderProgress(0, 0);
  $('folder-loading-path').textContent = d;
  $('folder-loading-path').title = d;
  $('folder-loading').hidden = false;
  status();
  let photos;
  try {
    photos = await invoke('open_job', { dir: d, requestId });
    if (requestId !== folderRequest) return false;
    jobActivating = true;
    $('folder-cancel').disabled = true;
    await invoke('activate_job', { requestId });
  } catch (e) {
    if (requestId === folderRequest) {
      fail(e);
      if (!jobVersion) $('welcome-message').textContent = 'Mappen kunde inte öppnas. Välj en annan mapp eller försök igen under Arkiv › Senaste mappar.';
    }
    return false;
  } finally {
    if (requestId === folderRequest) finishFolderOpen();
  }
  // Vid omläsning av samma mapp (nya eller borttagna bilder) behålls markören, markeringen och rullningen via filnamnen.
  const place = keepPlace && !resetView && $('dir').value.trim() === d ? { cur: view[cur]?.name, sel: new Set(all.filter((p) => sel.has(p.id)).map((p) => p.name)), top: grid.scrollTop } : null;
  all = photos;
  jobVersion++;
  if (duplicateDialog.open) {
    if (duplicateBusy) stopDuplicateScan();
    duplicateDialog.close();
  }
  edit = null;
  saved = null;
  invoke('low_disk').then((m) => m.length && toast(m.join(' '), 15000)).catch(() => {});
  invoke('cloud_only').then((n) => n && toast(`${n} ${n > 1 ? 'filer' : 'fil'} i mappen finns bara i molnet och visas inte. Välj "Behåll alltid på den här enheten" i OneDrive och öppna mappen igen.`)).catch(() => {});
  $('dir').value = d;
  $('dir').title = d;
  renderCrumbs(d);
  revealInTree(d);
  if (recentFolders[0] !== d) {
    recentFolders = [d, ...recentFolders.filter((path) => path !== d)].slice(0, 8);
    localStorage.setItem('recent-folders', JSON.stringify(recentFolders));
    renderTreeRecent();
    renderRecentFolders();
  }
  pre.clear(); fulls.clear();
  metaCache.clear();
  lastPulled = 0;
  lastConflicts = 0;
  sel = new Set();
  cur = 0; anchor = 0;
  view = [];
  if (resetView) {
    resetFilters();
    grid.scrollTop = 0;
    if (mode !== 'grid' || detail) setMode('grid');
  } else {
    filt.ids = null;
    paintFilterbar();
    applyFilter();
    if (place) {
      const at = view.findIndex((p) => p.name === place.cur);
      if (at >= 0) { cur = at; anchor = at; }
      sel = new Set(view.filter((p) => place.sel.has(p.name)).map((p) => p.id));
      grid.scrollTop = place.top;
      renderGrid(); show(); status();
    }
  }
  grid.focus();
  sharpRefresh();
  // Mått saknas i katalogen tills de lästs; läses i bakgrunden och miniatyrerna målas om.
  invoke('fill_dimensions').then((n) => n && refreshPhotos()).catch(() => {});
  return true;
}

// Ett värde i stapeln visar hur långt inläsningen har kommit; utan värde söks mapparna fortfarande igenom.
function folderProgress(done, total) {
  const bar = $('folder-progress');
  if (total) { bar.max = total; bar.value = done; } else { bar.removeAttribute('max'); bar.removeAttribute('value'); }
  $('folder-loading-text').textContent = total ? `Läser in bilder: ${done} av ${total}` : 'Söker efter bilder…';
}
window.__TAURI__.event.listen('folder-progress', ({ payload }) => {
  if (payload.requestId === folderRequest && jobOpening) folderProgress(payload.done, payload.total);
});

function finishFolderOpen() {
  jobOpening = false;
  jobActivating = false;
  $('folder-loading').hidden = true;
  status();
}

$('folder-cancel').onclick = () => {
  if (!jobOpening || jobActivating) return;
  const requestId = ++folderRequest;
  finishFolderOpen();
  (jobVersion ? grid : $('welcome-open')).focus();
  invoke('cancel_open_job', { requestId }).catch(() => {});
};

$('dir-refresh').onclick = (e) => { e.currentTarget.blur(); if ($('dir').value) openJob($('dir').value, { keepPlace: true }); };
$('view-grid').onclick = () => setMode('grid');
$('view-loupe').onclick = () => setMode('loupe');
$('view-detail').onclick = $('menu-detail').onclick = () => setMode('detail');
$('menu-grid').onclick = () => setMode('grid');
$('menu-preview').onclick = openPreview;
// I det rena helskärmsläget backar dubbelklick som Esc: först ur 100 %, sedan ur helskärmsläget.
$('loupe').addEventListener('dblclick', () => {
  if (cinema) return zoomed ? toggleZoom() : exitCinema();
  return mode === 'loupe' ? setMode('grid') : openPreview();
});
// Inzoomat: klicka och dra för att flytta bilden (som att skrolla, men med handen).
$('stage').addEventListener('pointerdown', (e) => {
  const box = e.target.closest('.zoom');
  if (!box || e.button !== 0) return;
  const start = { x: e.clientX, y: e.clientY, left: box.scrollLeft, top: box.scrollTop };
  box.setPointerCapture(e.pointerId);
  box.classList.add('dragging');
  const move = (ev) => { box.scrollLeft = start.left - (ev.clientX - start.x); box.scrollTop = start.top - (ev.clientY - start.y); };
  const end = () => { box.classList.remove('dragging'); box.removeEventListener('pointermove', move); box.removeEventListener('pointerup', end); box.removeEventListener('pointercancel', end); };
  box.addEventListener('pointermove', move);
  box.addEventListener('pointerup', end);
  box.addEventListener('pointercancel', end);
  e.preventDefault();
});
$('f-sort').onchange = (e) => { filt.sort = e.target.value; e.target.blur(); applyFilter(); };

// Kamerans färger i 100 %: sparas mellan körningar. Är man inzoomad laddas 100 % om med den nya inställningen.
// ---------- inställningar (sparas i webbvyns localStorage) ----------
const settings = {
  get theme() { return localStorage.getItem('theme') || 'system'; },
  get cameraLook() { return localStorage.getItem('cameraLook') !== 'off'; },
  get dngPreview() { return localStorage.getItem('dngPreview') || 'full'; },
  get dngLossy() { return localStorage.getItem('dngLossy') === 'on'; },
};
// Tema: mörkt, ljust eller som Windows (prefers-color-scheme följer Windows inställning). Titelraden följer med.
const systemDark = matchMedia('(prefers-color-scheme: dark)');
function applyTheme() {
  const t = settings.theme, light = t === 'light' || (t === 'system' && !systemDark.matches);
  document.documentElement.dataset.theme = light ? 'light' : 'dark';
  window.__TAURI__.window?.getCurrentWindow?.().setTheme(t === 'system' ? null : t).catch(() => {});
}
systemDark.addEventListener('change', applyTheme);
applyTheme();
invoke('set_camera_look', { on: settings.cameraLook });

$('settings-open').onclick = (e) => { e.currentTarget.blur(); openSettings(); };
function settingsTab(name) {
  const form = $('settings').querySelector('form');
  for (const f of form.querySelectorAll('fieldset')) f.hidden = (f.dataset.tab ?? 'faces') !== name; // ansiktsdelen läggs till av faces.js
  for (const b of $('settings-tabs').children) b.setAttribute('aria-selected', String(b.dataset.tab === name));
  $('settings-tabs').querySelector('[data-tab="faces"]').hidden = ![...form.querySelectorAll('fieldset')].some((f) => !f.dataset.tab);
}
$('settings-tabs').onclick = (e) => { if (e.target.dataset?.tab) settingsTab(e.target.dataset.tab); };
function openSettings(part) {
  invoke('codes_get').then((t) => { $('codes-text').value = t; $('codes-status').textContent = ''; });
  invoke('watermark_get').then(wmShow);
  invoke('stamp_get').then((s) => { $('stamp-name').value = s.name; $('stamp-rights').value = s.rights; $('stamp-captions').checked = s.captions; $('stamp-status').textContent = ''; });
  const f = $('settings').querySelector('form');
  f.elements.theme.value = settings.theme;
  $('camera-look').checked = settings.cameraLook;
  f.elements['dng-preview'].value = settings.dngPreview;
  $('dng-lossy').checked = settings.dngLossy;
  settingsTab($(`settings-${part}`)?.dataset.tab ?? 'general');
  $('settings').showModal();
}
$('settings').querySelector('form').onchange = async (e) => {
  const el = e.target;
  if (el.name === 'theme') { localStorage.setItem('theme', el.value); applyTheme(); }
  if (el.name === 'dng-preview') localStorage.setItem('dngPreview', el.value);
  if (el.id === 'dng-lossy') localStorage.setItem('dngLossy', el.checked ? 'on' : 'off');
  if (el.id === 'camera-look') {
    localStorage.setItem('cameraLook', el.checked ? 'on' : 'off');
    await invoke('set_camera_look', { on: el.checked });
    fulls.clear();
    if (zoomed) zoomIn(zoomCenter()); // 100 % laddas om med den nya inställningen
  }
};

$('stamp-save').onclick = async () => {
  const s = { name: $('stamp-name').value.trim(), rights: $('stamp-rights').value.trim(), captions: $('stamp-captions').checked };
  if (s.name && !s.rights) return void ($('stamp-status').textContent = 'Fyll i upphovsrätten.');
  try { await invoke('stamp_save', { settings: s }); } catch (err) { return void ($('stamp-status').textContent = String(err)); }
  $('stamp-status').textContent = s.name ? 'Sparat. Öppnade bilder uppdateras nu.' : 'Avstängt.';
};
// Enter i fälten sparar i stället för att stänga dialogen.
for (const id of ['stamp-name', 'stamp-rights']) $(id).onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); $('stamp-save').click(); } };

// ---------- filterraden ----------
function filterActive() {
  return !!(filt.ids || filt.flag.size || filt.rating || filt.color.size || filt.kind.size || filt.sharp.size || filt.text);
}
function paintFilterbar() {
  for (const b of document.querySelectorAll('#filterbar [data-f]')) b.setAttribute('aria-pressed', String(filt[b.dataset.f].has(b.dataset.v)));
  for (const b of document.querySelectorAll('#filterbar .star')) b.classList.toggle('on', +b.dataset.star <= filt.rating);
  $('f-rating-op').value = filt.ratingOp;
  $('filter-off').disabled = !filterActive();
  $('filter-toggle').classList.toggle('active', filterActive());
}
function changeFilter(fn) { fn(); paintFilterbar(); applyFilter(); }
for (const b of document.querySelectorAll('#filterbar [data-f]')) {
  b.onclick = () => { b.blur(); changeFilter(() => { const s = filt[b.dataset.f]; s.has(b.dataset.v) ? s.delete(b.dataset.v) : s.add(b.dataset.v); }); };
}
for (const b of document.querySelectorAll('#filterbar .star')) {
  // Samma stjärna igen tar bort betygsfiltret.
  b.onclick = () => { b.blur(); changeFilter(() => { filt.rating = filt.rating === +b.dataset.star ? 0 : +b.dataset.star; }); };
}
$('f-rating-op').onchange = (e) => { e.target.blur(); changeFilter(() => { filt.ratingOp = e.target.value; }); };
function clearFilters() {
  for (const k of ['flag', 'color', 'kind', 'sharp']) filt[k].clear();
  filt.rating = 0; filt.ratingOp = 'ge'; filt.text = ''; filt.ids = null; $('search').value = '';
}
// Filter av tar bort alla filter och sökningen men behåller sorteringen.
function resetFilters() { changeFilter(clearFilters); }
$('filter-toggle').onclick = (e) => {
  const open = $('filterbar').classList.toggle('open');
  e.currentTarget.setAttribute('aria-expanded', String(open));
};
$('filter-off').onclick = (e) => { e.currentTarget.blur(); resetFilters(); };
$('empty-reset').onclick = resetFilters;
// Kom igång visas när ingen mapp är öppen.
function quitApp() {
  if (dngRunning || expBusy || trashBusy) return toast('Vänta tills pågående arbete är klart innan du avslutar.');
  saveEdit().finally(() => invoke('quit'));
}
$('quit-open').onclick = (e) => { e.currentTarget.closest('details').open = false; quitApp(); };
$('about-open').onclick = async (e) => {
  e.currentTarget.closest('details').open = false;
  const v = await window.__TAURI__.app?.getVersion?.().catch(() => '') ?? '';
  $('about-version').textContent = v ? `Version ${v}` : '';
  $('about-dlg').showModal();
};
// ---------- bildregistret ----------
const regDialog = $('register');
let regRoots = '', regTimer = 0;
const regCall = (command, args) => invoke(command, args).then(renderRegister).catch((err) => { $('reg-status').textContent = String(err); });
async function renderRegister() {
  const s = await invoke('register_status').catch((err) => { $('reg-status').textContent = String(err); });
  if (!s || !regDialog.open) return;
  $('reg-count').textContent = `${s.images} ${s.images === 1 ? 'bild' : 'bilder'} i registret (${s.dir})`;
  const roots = JSON.stringify(s.roots);
  if (roots !== regRoots) { // bygg bara om vid ändring, annars tappar knapparna fokus
    regRoots = roots;
    $('reg-roots').replaceChildren(...s.roots.map((r) => {
      const row = el('li', '');
      const shown = r.dir.length > 56 ? `${r.dir.slice(0, 22)}…${r.dir.slice(-32)}` : r.dir; // hela sökvägen finns som tips
      const dir = el('span', '', shown);
      dir.title = r.dir;
      row.append(dir);
      if (r.recursive) row.append(el('span', 'muted', 'med undermappar'));
      if (!r.connected) row.append(el('span', 'muted', 'inte inkopplad'));
      const remove = el('button', '', 'Ta ur listan');
      remove.type = 'button';
      remove.setAttribute('aria-label', `Ta ${r.dir} ur listan`);
      remove.onclick = () => regCall('register_remove_root', { volume: r.volume, path: r.path });
      row.append(remove);
      return row;
    }));
  }
  const copy = s.snapshot ? s.snapshot.split(/[\\/]/).pop().replace(/\.db$/, '') : '';
  $('reg-sync').textContent = !s.sync ? 'Ingen kopia i molnet.' : copy ? `Kopia i ${s.sync}. Senast: ${copy}` : `Kopia i ${s.sync}. Ingen kopia skriven än.`;
  $('reg-sync-off').hidden = !s.sync;
  $('reg-status').textContent = s.running ? 'Läser mapparna…' : s.error ? `Allt gick inte att läsa eller kopiera: ${s.error}` : '';
}
$('reg-open').onclick = (e) => {
  e.currentTarget.closest('details').open = false;
  regRoots = '';
  regDialog.showModal();
  renderRegister();
  regTimer = setInterval(renderRegister, 2000);
};
regDialog.onclose = () => clearInterval(regTimer);
$('reg-run').onclick = () => regCall('register_run');
$('reg-add').onclick = async () => {
  const dir = await chooseFolder('Välj mapp till registret');
  if (dir) regCall('register_add_root', { dir });
};
$('reg-sync-off').onclick = () => regCall('register_set_sync', { dir: null });
$('reg-sync-pick').onclick = async () => {
  const dir = await chooseFolder('Välj molnmapp för kopian');
  if (!dir) return;
  try {
    const found = await invoke('register_snapshot_in', { dir });
    const here = found && (await invoke('register_status')).images;
    if (found && await confirm(`Mappen har redan en kopia: ${found.path.split(/[\\/]/).pop()}, med ${found.images} bilder. Registret på den här datorn har ${here}. Ersätta registret och inställningarna med kopian? Det nuvarande registret sparas undan men slås inte ihop med kopian.`)) {
      const n = await invoke('register_restore', { snapshot: found.path });
      toast(`Återställde ${n} bilder. Starta om Urval så att inställningarna läses in.`, 10000);
    }
  } catch (err) {
    $('reg-status').textContent = String(err);
    return;
  }
  regCall('register_set_sync', { dir });
};
$('about-update').onclick = () => { $('about-dlg').close(); checkUpdate(true); };
const openHelp = () => { renderKeys(); $('help-dlg').showModal(); };
$('help').onclick = openHelp;
$('welcome-open').onclick = () => $('browse').click();
$('welcome-import').onclick = () => $('import-open').click();
$('browse').onclick = async (e) => {
  e.currentTarget.blur();
  const d = await chooseFolder('Välj mapp med bilder', jobOpening ? '' : $('dir').value);
  if (d) openJob(d);
};

// ---------- import ----------
const importDialog = $('import-dialog');
let choosingFolder = false;
let importBusy = false, importDestination = '', importPreviewVersion = 0, importPreviewTimer = 0, importPreviewRunning = false, importReturnFocus;
let importCards = [], cardPollBusy = false;
const importSources = new Map(), pendingCards = new Set();
const defaultImportTemplate = $('import-template').value;
const importArgs = () => ({
  sources: [...importSources.keys()],
  destination: $('import-destination').value.trim(),
  jobName: $('import-job').value.trim(),
  template: $('import-template').value.trim(),
});

async function chooseFolder(title, path = '') {
  if (choosingFolder) return null;
  choosingFolder = true;
  try { return await window.__TAURI__.dialog.open({ directory: true, title, defaultPath: path.trim() || undefined }); }
  finally { choosingFolder = false; }
}

function renderImportSources() {
  const rows = [...importSources].map(([path, label]) => {
    const row = el('li', 'import-source');
    const caption = el('span', '');
    caption.append(el('strong', '', label), el('small', '', path));
    const remove = el('button', '', 'Ta bort');
    remove.type = 'button';
    remove.setAttribute('aria-label', `Ta bort ${label}`);
    remove.onclick = () => {
      importSources.delete(path);
      renderImportSources();
      $('import-add-source').focus();
      queueImportPreview();
    };
    row.append(caption, remove);
    return row;
  });
  $('import-sources').replaceChildren(...rows);
  $('import-sources').hidden = !rows.length;
  $('import-source-empty').hidden = !!rows.length || importCards.length > 0;
  const cards = importCards.filter(({ path }) => !importSources.has(path)).map(({ path, label }) => {
    const button = el('button', '', label);
    button.type = 'button'; button.title = path;
    button.onclick = () => addImportSource(path, label);
    return button;
  });
  $('import-cards').replaceChildren(...cards);
  $('import-cards').hidden = cards.length === 0;
}

function addImportSource(path, label) {
  if (importSources.has(path)) return;
  importSources.set(path, label || filename(path.replace(/[\\/]+$/, '')) || path);
  renderImportSources();
  queueImportPreview();
}

function setImportProblems(problems = []) {
  $('import-problems').replaceChildren(...problems.map((problem) => el('li', '', problem)));
  $('import-problems').hidden = problems.length === 0;
}

function queueImportPreview() {
  importPreviewVersion++;
  clearTimeout(importPreviewTimer);
  $('import-run').disabled = true;
  $('import-examples').hidden = true;
  $('import-progress').hidden = true;
  $('import-open-destination').hidden = true;
  setImportProblems();
  const args = importArgs();
  const missing = !args.sources.length ? 'Välj en källa.' : !args.destination ? 'Ange en målmapp.'
    : !args.template ? 'Ange en namngivningsmall.' : '';
  $('import-preview').textContent = missing || 'Kontrollerar filer och filnamn…';
  if (!missing && !importPreviewRunning) {
    importPreviewTimer = setTimeout(() => previewImport(args, importPreviewVersion), 250);
  }
}

async function previewImport(args, version) {
  importPreviewRunning = true;
  try {
    const plan = await invoke('import_preview', args);
    if (version !== importPreviewVersion || !importDialog.open) return;
    $('import-preview').textContent = plan.files
      ? `${plan.files.toLocaleString(window.__lang === 'sv' ? 'sv-SE' : window.__lang || 'sv-SE')} ${plan.files === 1 ? 'fil' : 'filer'} · ${mb(plan.bytes)}`
      : 'Källan innehåller inga filer att importera.';
    $('import-examples').replaceChildren(...plan.examples.map((name) => el('li', '', name)));
    $('import-examples').hidden = plan.examples.length === 0;
    $('import-run').disabled = !plan.files;
  } catch (error) {
    if (version === importPreviewVersion && importDialog.open) {
      $('import-preview').textContent = 'Importen kan inte starta.';
      setImportProblems([String(error)]);
    }
  } finally {
    importPreviewRunning = false;
    if (version !== importPreviewVersion && importDialog.open && !importBusy) queueImportPreview();
  }
}

async function openImport() {
  if (importDialog.open || jobOpening || trashBusy || expBusy || dngRunning || choosingFolder
      || document.querySelector('dialog[open]') || await pendingMetadata() || importDialog.open) return false;
  importSources.clear();
  $('import-job').value = '';
  $('import-destination').value = '';
  $('import-template').value = localStorage.getItem('import-template') || defaultImportTemplate;
  renderImportSources();
  queueImportPreview();
  const active = document.activeElement;
  importReturnFocus = active?.closest('#app-menu details')?.querySelector('summary') || active;
  importDialog.showModal();
  return true;
}
$('import-open').onclick = async () => {
  if (!await openImport()) return;
  for (const { path, label } of importCards) {
    if (importCards.length === 1 || pendingCards.has(path)) addImportSource(path, label);
  }
  pendingCards.clear();
};
$('import-add-source').onclick = async () => {
  const path = await chooseFolder('Välj källa att importera från');
  if (path && importDialog.open) addImportSource(path);
};
$('import-browse-destination').onclick = async () => {
  const path = await chooseFolder('Välj målmapp för importen', $('import-destination').value);
  if (!path || !importDialog.open) return;
  $('import-destination').value = path;
  queueImportPreview();
};
for (const id of ['import-job', 'import-template', 'import-destination']) $(id).oninput = queueImportPreview;
$('import-cancel').onclick = () => importDialog.close();
importDialog.addEventListener('cancel', (e) => { if (importBusy) e.preventDefault(); });
importDialog.addEventListener('close', () => {
  importPreviewVersion++;
  clearTimeout(importPreviewTimer);
  if (document.activeElement === document.body) importReturnFocus?.focus();
});
async function openImportDestination() {
  if (await openJob(importDestination, { resetView: true })) {
    importDialog.close();
    grid.focus();
    return true;
  }
  return false;
}
$('import-open-destination').onclick = openImportDestination;

$('import-form').onsubmit = async (e) => {
  e.preventDefault();
  if (importBusy || $('import-run').disabled) return;
  const args = importArgs();
  importDestination = args.destination;
  importBusy = $('import-options').disabled = $('import-run').disabled = $('import-cancel').disabled = true;
  $('import-open-destination').hidden = true;
  $('import-examples').hidden = true;
  $('import-progress').removeAttribute('value');
  $('import-progress').hidden = false;
  $('import-preview').textContent = 'Kopierar och verifierar…';
  setImportProblems();
  try {
    const result = await invoke('import_run', args);
    localStorage.setItem('import-template', args.template);
    const parts = [`${result.imported} importerade`, result.duplicates && `${result.duplicates} redan kopierade eller dubbletter`,
      result.failed && `${result.failed} med fel`, result.pending && `${result.pending} kvar`].filter(Boolean);
    if (!result.failed && !result.pending && !result.problems.length) {
      if (await openImportDestination()) {
        toast(`Import klar. ${parts.join(', ')}.`);
        return;
      }
      result.problems.push('Importen är klar, men målmappen kunde inte öppnas.');
    }
    $('import-preview').textContent = parts.join(' · ');
    setImportProblems(result.problems);
    $('import-open-destination').hidden = !result.imported && !result.duplicates;
  } catch (error) {
    $('import-preview').textContent = 'Importen kunde inte slutföras.';
    setImportProblems([String(error)]);
  } finally {
    importBusy = $('import-options').disabled = $('import-run').disabled = $('import-cancel').disabled = false;
    $('import-progress').hidden = true;
  }
};

window.__TAURI__.event.listen('import-progress', ({ payload }) => {
  if (!importBusy || !payload.total) return;
  const progress = $('import-progress');
  progress.max = payload.total; progress.value = payload.done;
  const perSource = Array.isArray(payload.sources) ? payload.sources.map((s) => `${s.label}: ${s.done}/${s.total}`).join(' · ') : '';
  $('import-preview').textContent = `Kopierar och verifierar ${payload.done} av ${payload.total} filer…${perSource ? ` ${perSource}` : ''}`;
});

async function pollImportCards() {
  if (cardPollBusy) return;
  cardPollBusy = true;
  try {
    const found = await invoke('import_cards');
    if (!Array.isArray(found)) return;
    const oldPaths = new Set(importCards.map((card) => card.path));
    const newPaths = new Set(found.map((card) => card.path));
    for (const { path } of found) if (!oldPaths.has(path)) pendingCards.add(path);
    for (const path of pendingCards) if (!newPaths.has(path)) pendingCards.delete(path);
    const changed = oldPaths.size !== newPaths.size || [...oldPaths].some((path) => !newPaths.has(path));
    importCards = found;
    if (importBusy || choosingFolder) return;
    if (changed && importDialog.open) {
      renderImportSources();
      if ([...importSources.keys()].some((path) => oldPaths.has(path) && !newPaths.has(path))) queueImportPreview();
    }
    if (!pendingCards.size || jobOpening || saving || editChanges().length || appMenu.querySelector('details[open]')) return;
    if (importDialog.open || await openImport()) {
      for (const { path, label } of found) if (pendingCards.has(path)) addImportSource(path, label);
      pendingCards.clear();
    }
  } catch { /* Ett tillfälligt övervakningsfel påverkar inte manuell import. */ }
  finally { cardPollBusy = false; }
}

// Märkremsan: samma stjärna eller färg igen tar bort den, som tangenterna.
for (const b of document.querySelectorAll('.mstar')) {
  b.onclick = () => { b.blur(); const n = +b.dataset.rate; mark({ rating: targets().every((p) => p.rating === n) ? 0 : n }); };
  b.onmouseenter = () => { for (const o of document.querySelectorAll('.mstar')) o.classList.toggle('hov', +o.dataset.rate <= +b.dataset.rate); };
  b.onmouseleave = () => { for (const o of document.querySelectorAll('.mstar')) o.classList.remove('hov'); };
}
for (const b of document.querySelectorAll('.msw')) b.onclick = () => { b.blur(); mark({ color: b.dataset.color }); };
$('mark-pick').onclick = () => toggleFlag('pick');
$('mark-reject').onclick = () => toggleFlag('reject');
$('select-all').onclick = () => selectWhere(() => true);

// ---------- dubbletter ----------
const duplicateDialog = $('duplicates-dialog'), duplicateForm = $('duplicates-form');
const duplicateStatus = $('duplicates-status'), duplicateProgress = $('duplicates-progress');
const duplicateHints = {
  exact: 'Jämför filernas innehåll byte för byte.',
  exif: 'Jämför EXIF-uppgifter från fotograferingen när filerna har olika storlek. Hittar serier, men inte nedskalade eller redigerade kopior (till exempel för Facebook): använd Visuellt lika för dem.',
  visual: 'Jämför hur bilderna ser ut. Hittar även nedskalade, omkomprimerade och ljus- eller kontrastjusterade kopior, men inte beskurna kopior med annat bildformat. Granska träffarna sida vid sida i rutnätet.',
};
let duplicateGroups = [], duplicateCancel = false;
const duplicateKind = () => duplicateForm.elements.kind.value;

function resetDuplicateResults() {
  duplicateGroups = [];
  $('duplicates-groups').replaceChildren();
  $('duplicates-more').hidden = true;
  $('duplicates-show-all').hidden = true;
  duplicateDialog.querySelector('.duplicates-results').hidden = true;
  duplicateStatus.textContent = '';
  $('duplicates-hint').textContent = duplicateHints[duplicateKind()];
}

function showDuplicateMembers(members) {
  const ids = new Set(members.map(({ id }) => id));
  duplicateDialog.close();
  changeFilter(() => {
    clearFilters();
    filt.ids = ids;
  });
  if (mode !== 'grid') setMode('grid');
  ensureVisible();
  grid.focus();
}

function renderDuplicateGroups() {
  const list = $('duplicates-groups');
  const first = list.children.length;
  const batch = duplicateGroups.slice(first, first + 30);
  for (const [index, { members }] of batch.entries()) {
    const i = first + index + 1;
    const row = el('li', 'duplicate-group');
    const button = el('button', '', 'Visa i rutnätet');
    button.type = 'button';
    button.setAttribute('aria-label', `Visa grupp ${i} i rutnätet`);
    button.onclick = () => showDuplicateMembers(members);
    const heading = el('div', 'row duplicate-group-head');
    const images = new Set(members.map(({ id }) => id)).size;
    heading.append(el('strong', 'grow', `Grupp ${i} · ${images} bilder`), button);
    const files = el('ul', 'duplicate-files');
    files.append(...members.slice(0, 6).map(({ name }) => el('li', '', name)));
    if (members.length > 6) files.append(el('li', 'muted', `+ ${members.length - 6} filer`));
    row.append(heading, files);
    list.append(row);
  }
  $('duplicates-more').hidden = list.children.length >= duplicateGroups.length;
  return list.children[first];
}

$('duplicates-open').onclick = () => {
  if (jobOpening || duplicateBusy || !all.length) return;
  resetDuplicateResults();
  duplicateDialog.showModal();
};
$('duplicates-kind').onchange = resetDuplicateResults;
$('duplicates-more').onclick = () => renderDuplicateGroups()?.querySelector('button').focus();
$('duplicates-show-all').onclick = () => showDuplicateMembers(duplicateGroups.flatMap(({ members }) => members));

async function stopDuplicateScan() {
  if (!duplicateBusy || duplicateCancel) return;
  duplicateCancel = true;
  duplicateStatus.textContent = 'Avbryter sökningen…';
  $('duplicates-close').disabled = true;
  try { await invoke('cancel_duplicates'); }
  catch (error) {
    if (!duplicateBusy || !duplicateDialog.open) return;
    duplicateCancel = false;
    $('duplicates-close').disabled = false;
    duplicateStatus.textContent = `Kunde inte avbryta: ${error}`;
  }
}
$('duplicates-close').onclick = () => duplicateBusy ? stopDuplicateScan() : duplicateDialog.close();
duplicateDialog.addEventListener('cancel', (event) => {
  if (!duplicateBusy) return;
  event.preventDefault();
  stopDuplicateScan();
});

duplicateForm.onsubmit = async (event) => {
  event.preventDefault();
  if (duplicateBusy || jobOpening || !all.length) return;
  const version = jobVersion, kind = duplicateKind();
  const current = () => duplicateDialog.open && version === jobVersion;
  duplicateBusy = true;
  duplicateCancel = false;
  resetDuplicateResults();
  $('duplicates-kind').disabled = true;
  $('duplicates-run').disabled = true;
  $('duplicates-close').textContent = 'Avbryt';
  $('duplicates-close').focus();
  duplicateStatus.textContent = 'Söker efter dubbletter…';
  duplicateProgress.removeAttribute('value');
  duplicateProgress.hidden = false;
  try {
    const { groups, skipped } = await invoke('find_duplicates', { kind });
    if (!current() || duplicateCancel) return;
    const count = groups.length;
    const summary = count ? `${count} ${count === 1 ? 'träffgrupp' : 'träffgrupper'}` : 'Inga träffar';
    const omitted = skipped ? ` · ${skipped} ${skipped === 1 ? 'fil kunde' : 'filer kunde'} inte jämföras` : '';
    duplicateStatus.textContent = summary + omitted;
    if (!count) return;
    duplicateGroups = groups;
    duplicateDialog.querySelector('.duplicates-results').hidden = false;
    $('duplicates-show-all').hidden = count === 1;
    renderDuplicateGroups();
  } catch (error) {
    if (current() && !duplicateCancel) duplicateStatus.textContent = `Sökningen misslyckades: ${error}`;
  } finally {
    if (current() && duplicateCancel) duplicateStatus.textContent = 'Sökningen avbröts.';
    duplicateBusy = false;
    $('duplicates-kind').disabled = false;
    $('duplicates-run').disabled = false;
    $('duplicates-close').disabled = false;
    $('duplicates-close').textContent = 'Stäng';
    duplicateProgress.hidden = true;
    status();
  }
};

window.__TAURI__.event.listen('duplicate-progress', ({ payload: { done, total } }) => {
  if (!duplicateBusy || duplicateCancel || !duplicateDialog.open || !total) return;
  duplicateProgress.max = total;
  duplicateProgress.value = done;
});

$('trash-open').onclick = () => {
  const ids = all.filter((photo) => photo.flag === 'reject').map((photo) => photo.id);
  openTrash(ids, `Flytta ${ids.length} ${ids.length === 1 ? 'avvisad bild' : 'avvisade bilder'} till Papperskorgen i Windows? Det gäller hela den öppna mappen, inklusive undermappar och bilder som döljs av filtret.`);
};

/// Flyttar de avvisade bilderna bland `ids` till Papperskorgen efter en bekräftelse med `question`.
async function openTrash(ids, question) {
  if (jobOpening || trashBusy || await pendingMetadata()) return;
  if (!ids.length) return;

  const dialog = $('trash-dialog');
  const confirm = $('trash-confirm');
  const close = $('trash-close');
  $('trash-title').textContent = 'Radera avvisade bilder';
  $('trash-message').textContent = question;
  $('trash-errors').replaceChildren();
  $('trash-progress').hidden = true;
  confirm.hidden = false;
  confirm.disabled = false;
  close.textContent = 'Avbryt';
  close.disabled = false;
  confirm.onclick = async () => {
    if (trashBusy) return;
    trashBusy = true;
    confirm.disabled = true;
    close.disabled = true;
    $('trash-message').textContent = 'Flyttar avvisade bilder till Papperskorgen i Windows…';
    $('trash-progress').removeAttribute('value');
    $('trash-progress').hidden = false;
    try {
      const result = await invoke('trash_rejected', { ids });
      const remaining = new Set(result.photos.map((photo) => photo.id));
      if (!remaining.has(view[cur]?.id)) zoomed = false;
      if (two?.ids.some((id) => !remaining.has(id))) two = null;
      for (const id of ids) {
        if (!remaining.has(id)) { pre.delete(id); metaCache.delete(id); }
      }
      all = result.photos;
      applyFilter();
      const message = `Flyttade till Papperskorgen i Windows: ${result.moved}.`;
      if (!result.errors.length) { dialog.close(); toast(message); }
      else {
        $('trash-message').textContent = message;
        $('trash-errors').append(...result.errors.map((error) => el('li', '', error)));
      }
    } catch (e) {
      $('trash-message').textContent = `Det gick inte att flytta bilderna: ${e}`;
    } finally {
      trashBusy = false;
      $('trash-progress').hidden = true;
      confirm.hidden = true;
      close.textContent = 'Stäng';
      close.disabled = false;
      status();
      if (dialog.open) close.focus();
    }
  };
  dialog.showModal();
}

window.__TAURI__.event.listen('trash-progress', ({ payload }) => {
  if (!trashBusy || !$('trash-dialog').open) return;
  const { done, total, phase } = payload || {};
  if (!Number.isInteger(done) || !Number.isInteger(total) || total < 1 || done < 0 || done > total) return;
  const progress = $('trash-progress');
  progress.max = total;
  progress.value = done;
  progress.hidden = false;
  $('trash-message').textContent = phase === 'reconciling'
    ? 'Kontrollerar filerna och uppdaterar rutnätet…'
    : `Behandlat ${done} av ${total} bilder. Filerna kontrolleras innan resultatet visas.`;
});

$('trash-dialog').addEventListener('cancel', (e) => { if (trashBusy) e.preventDefault(); });

// ---------- snabbmeny för markerade bilder ----------
// Högerklick (eller menytangenten / Skift+F10) i rutnätet: allt som går att göra med de markerade bilderna.
const ctx = $('ctx');
function openContextMenu(x, y) {
  const n = targets().length;
  if (!n || jobOpening) return;
  $('ctx-title').textContent = n === 1 ? '1 bild' : `${n} bilder`;
  const clash = targets().some((p) => p.conflicts?.length);
  for (const act of ['keep-ours', 'keep-theirs']) ctx.querySelector(`[data-act="${act}"]`).hidden = !clash;
  ctx.showPopover();
  const r = ctx.getBoundingClientRect();
  ctx.style.left = `${Math.max(4, Math.min(x, innerWidth - r.width - 4))}px`;
  ctx.style.top = `${Math.max(4, Math.min(y, innerHeight - r.height - 4))}px`;
  ctx.querySelector('button')?.focus();
}
// Exportdialogen behåller mottagare, snabbval och format som de står när den öppnas.
function openExportAs(target, social, mode) {
  Object.assign($('exp-target'), { value: target });
  Object.assign($('exp-social'), { value: social });
  if (mode) $('exp-mode').value = mode;
  $('exp-open').click();
  if (mode) $('exp-mode').dispatchEvent(new Event('change'));
}
const CTX = {
  pick: () => mark({ flag: 'pick' }),
  reject: () => mark({ flag: 'reject' }),
  unflag: () => mark({ flag: '' }),
  lightroom: () => openInLightroom(targets().map((p) => p.id)),
  reveal: () => invoke('reveal_original', { id: targets()[0].id }).catch((err) => fail(String(err))),
  export: () => $('exp-open').click(),
  backup: () => openExportAs('', '', 'original'),
  social: () => { openExportAs('', '', 'jpeg'); $('exp-social').focus(); },
  send: () => { $('exp-open').click(); $('exp-target').focus(); },
  dng: () => $('dng-open').click(),
  rename: () => openRename(),
  'keep-ours': () => resolveSelected(false),
  'keep-theirs': () => resolveSelected(true),
  move: async () => {
    const marked = targets();
    if (!marked.length || trashBusy || jobOpening) return;
    const dest = await chooseFolder(`Flytta ${marked.length === 1 ? 'bilden' : `${marked.length} bilder`} till mapp`, $('dir').value);
    if (!dest) return;
    trashBusy = true;
    $('trash-title').textContent = 'Flytta bilder';
    $('trash-message').textContent = 'Flyttar …';
    $('trash-errors').replaceChildren();
    $('trash-progress').removeAttribute('value');
    $('trash-progress').hidden = false;
    $('trash-confirm').hidden = true;
    $('trash-close').textContent = 'Stäng';
    $('trash-close').disabled = true;
    $('trash-dialog').showModal();
    let message, errors = [];
    try {
      const ids = marked.map((p) => p.id), result = await invoke('move_images', { ids, dest });
      const remaining = new Set(result.photos.map((photo) => photo.id));
      if (!remaining.has(view[cur]?.id)) zoomed = false;
      if (two?.ids.some((id) => !remaining.has(id))) two = null;
      for (const id of ids) if (!remaining.has(id)) { pre.delete(id); metaCache.delete(id); }
      all = result.photos;
      applyFilter();
      errors = result.errors;
      message = `Flyttade ${result.moved} ${result.moved === 1 ? 'bild' : 'bilder'} till ${dest}.`;
      // Ligger målmappen under den öppna mappen läses den om, så att de flyttade bilderna syns där de nu finns.
      if (result.moved && normPath(dest).startsWith(`${normPath($('dir').value)}\\`)) { trashBusy = false; openJob($('dir').value, { keepPlace: true }); }
    } catch (e) { message = `Det gick inte att flytta bilderna: ${e}`; }
    trashBusy = false;
    status();
    $('trash-progress').hidden = true;
    $('trash-close').disabled = false;
    if (!errors.length) { $('trash-dialog').close(); toast(message); return; }
    $('trash-message').textContent = message;
    $('trash-errors').replaceChildren(...errors.map((error) => el('li', '', error)));
  },
  trash: async () => {
    const marked = targets();
    await mark({ flag: 'reject' });
    const ids = marked.filter((p) => p.flag === 'reject').map((p) => p.id); // utan dem som inte gick att avvisa
    openTrash(ids, `Flytta ${ids.length === 1 ? 'den markerade bilden' : `de ${ids.length} markerade bilderna`} till Papperskorgen i Windows? De markeras som avvisade och flyttas med tillhörande RAW/JPEG och sidofiler. Du kan återställa dem från Papperskorgen.`);
  },
};
ctx.addEventListener('click', (e) => {
  const b = e.target.closest('button[data-act]');
  if (!b) return;
  ctx.hidePopover();
  CTX[b.dataset.act]();
});
ctx.addEventListener('keydown', (e) => {
  const items = [...ctx.querySelectorAll('button')];
  const i = items.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    items[(i + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length].focus();
  }
  e.stopPropagation(); // rutnätets tangenter gäller inte medan menyn är öppen
});
ctx.addEventListener('toggle', (e) => { if (e.newState === 'closed' && !document.querySelector('dialog[open]')) grid.focus(); });
grid.addEventListener('contextmenu', (e) => {
  if (!e.target.closest('.cell')) return;
  e.preventDefault();
  openContextMenu(e.clientX, e.clientY);
});
$('loupe').addEventListener('contextmenu', (e) => {
  if (e.target.closest('video')) return; // videons egen meny ska vara kvar
  e.preventDefault();
  openContextMenu(e.clientX, e.clientY);
});
document.addEventListener('keydown', (e) => {
  if (mode !== 'grid' || document.querySelector('dialog[open]') || !(e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey))) return;
  const cell = cells.get(view[cur]?.id);
  if (!cell) return;
  e.preventDefault();
  const r = cell.getBoundingClientRect();
  openContextMenu(r.left + r.width / 2, r.top + r.height / 2);
});

// ---------- metadata, XMP och kameror (steg 4) ----------
const FIELD_NAMES = { rating: 'Betyg', label: 'Färgetikett', caption: 'Bildtext', keywords: 'Nyckelord', creator: 'Kreatör', rights: 'Upphovsrätt' };
const TEXT_FIELDS = ['caption', 'keywords', 'creator', 'rights'];
// Nyhetsfälten kommer från kärnans register (fields.rs), så att panelen alltid har samma fält som XMP och exporten.
invoke('text_fields').then((fs) => {
  const box = $('news-fields');
  const editPhotos = edit ? all.filter((p) => edit.ids.includes(p.id)) : [];
  for (const f of fs) if (f.key !== 'data_mining') $('rep-field').append(new Option(f.label, f.key));
  for (const f of fs.filter((f) => f.news)) {
    const lab = el('label', '', f.label + ' ');
    let inp;
    if (f.choices.length) {
      inp = el('select');
      inp.name = f.key;
      inp.append(new Option('', ''), ...f.choices.map(([code, text]) => new Option(text, code)));
    } else {
      inp = el('input');
      Object.assign(inp, { name: f.key, spellcheck: false, placeholder: f.list ? 'flera skiljs med komma' : '' });
    }
    lab.append(inp);
    box.append(f.key === 'persons' ? splitPersons(lab, inp) : lab);
    TEXT_FIELDS.push(f.key);
    FIELD_NAMES[f.key] = f.label;
    if (edit) populateEditField(f.key, targets());
  }
  // Det som bildtexten byggs av ligger framme, resten under Nyhetsfält.
  for (const k of ['persons', 'headline', 'city', 'province', 'country']) $('main-fields').append(editForm.elements[k].parentElement);
  for (const k of ['headline', 'city', 'province', 'country']) suggestNames(editForm.elements[k], k);
  suggestNames(editForm.elements.keywords, 'keywords', true);
  editForm.elements.city.parentElement.after($('city-suggest'));
  $('news-vars').textContent = fs.map((f) => `{${f.var}}`).join(' ');
  schedulePanel();
}).catch((e) => fail(`Nyhetsfälten kunde inte läsas: ${e}`));
// ---------- namnförslag och personfält ----------
// "Ibrahimovic" ska hitta Ibrahimović: accenter och versaler räknas inte.
const foldName = (s) => s.normalize('NFD').replace(/\p{M}/gu, '').toLocaleLowerCase();
const known = {}, typed = {}; // förslag per fält, och det som skrivits sedan programmet startade

/// Förslag under ett fält med tidigare värden. Pil ner och Enter (eller Tabb) väljer, liksom ett klick; inget väljs av sig självt,
/// så att ett nytt namn som liknar ett gammalt kan skrivas.
function suggestNames(input, key = 'persons', list = false) {
  let box = null, at = -1;
  // I ett listfält gäller förslaget det sista ledet.
  const head = () => (list ? input.value.match(/^(.*[,;]\s*)?/)[0] : '');
  const load = async () => {
    const found = await invoke('field_values', { key }).catch(() => known[key] ?? []);
    known[key] = [...new Set([...found, ...(typed[key] ?? [])])];
  };
  const close = () => { box?.remove(); box = null; at = -1; };
  // change skickas också: ett värde satt av programmet ger ingen när fältet lämnas, och då skulle det inte sparas.
  const pick = (name) => { close(); input.value = head() + name; for (const type of ['input', 'change']) input.dispatchEvent(new Event(type, { bubbles: true })); };
  const show = () => {
    close();
    const q = foldName(input.value.slice(head().length).trim());
    if (!q && key === 'persons') return;
    const used = list ? splitNames(head()).map(foldName) : [];
    const hits = (known[key] ?? []).map((n) => [n, foldName(n)]).filter(([, f]) => f !== q && f.includes(q) && !used.includes(f))
      .sort(([, a], [, b]) => !a.startsWith(q) - !b.startsWith(q)).slice(0, 8);
    if (!hits.length) return;
    box = el('div', 'name-hits');
    box.popover = 'manual';
    box.setAttribute('role', 'listbox');
    for (const [name] of hits) {
      const b = el('button', '', name);
      Object.assign(b, { type: 'button', tabIndex: -1, onmousedown: (e) => { e.preventDefault(); pick(name); } });
      b.setAttribute('role', 'option');
      box.append(b);
    }
    // Inne i en öppen dialog, annars går listan inte att klicka i.
    (input.closest('dialog') ?? document.body).append(box);
    box.showPopover();
    const r = input.getBoundingClientRect();
    box.style.minWidth = `${r.width}px`;
    box.style.left = `${Math.min(r.left, innerWidth - box.offsetWidth - 8)}px`;
    box.style.top = `${r.bottom + box.offsetHeight + 4 > innerHeight ? r.top - box.offsetHeight - 2 : r.bottom + 2}px`;
  };
  input.autocomplete = 'off';
  input.addEventListener('focus', load);
  input.addEventListener('change', () => (typed[key] ??= new Set()) && (list ? splitNames(input.value) : [input.value.trim()]).forEach((v) => v && typed[key].add(v)));
  // Ett klick i fältet visar de vanligaste värdena, utan att något behöver skrivas.
  if (key !== 'persons') input.addEventListener('click', async () => { await load(); if (document.activeElement === input) show(); });
  input.addEventListener('input', (e) => { if (e.isTrusted) show(); });
  input.addEventListener('blur', close);
  input.addEventListener('keydown', (e) => {
    if (!box) return;
    const items = [...box.children];
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      at = (at + (e.key === 'ArrowDown' ? 1 : at < 0 ? 0 : -1) + items.length) % items.length;
      items.forEach((b, i) => b.setAttribute('aria-selected', String(i === at)));
      e.preventDefault();
    } else if (e.key === 'Escape') {
      close();
      e.preventDefault();
      e.stopPropagation();
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      // Enter går sedan vidare till fältets vanliga Enter, som sparar.
      if (at >= 0) pick(items[at].textContent); else close();
    }
  });
}

const splitNames = (s) => s.split(/[,;]/).map((n) => n.trim()).filter(Boolean);
const personsBox = el('div', 'persons-list');

/// Personfältet visas som ett fält per namn och alltid ett tomt. Det dolda fältet `persons` är det som sparas.
function splitPersons(label, input) {
  const row = el('div', 'persons');
  input.type = 'hidden';
  row.append(el('span', '', label.firstChild.textContent.trim()), personsBox, input);
  personsBox.addEventListener('focusout', (e) => { if (!personsBox.contains(e.relatedTarget)) setTimeout(() => { if (!personsBox.contains(document.activeElement)) renderPersons(); }); });
  return row;
}

function personField(value) {
  const f = el('input');
  Object.assign(f, { value, spellcheck: false, ariaLabel: 'Person' });
  suggestNames(f);
  f.addEventListener('input', () => {
    // Ett komma delar upp i flera fält.
    if (/[,;]/.test(f.value)) {
      const parts = splitNames(f.value);
      f.value = parts.shift() ?? '';
      f.after(...parts.map(personField));
    }
    editForm.elements.persons.value = [...personsBox.children].flatMap((x) => splitNames(x.value)).join(', ');
    if (personsBox.lastElementChild.value.trim()) personsBox.append(personField(''));
    labelPersons();
  });
  return f;
}

function labelPersons() {
  const mixed = edit?.mixed;
  [...personsBox.children].forEach((f, i, all) => { f.placeholder = i < all.length - 1 ? '' : mixed ? 'Lägg till på alla' : 'Namn'; });
}

function renderPersons() {
  personsBox.replaceChildren(...splitNames(editForm.elements.persons.value).map(personField), personField(''));
  labelPersons();
}

const metaCache = new Map(); // id -> [[tagg, värde], ...]
const editForm = $('edit');
let panelTimer = 0, lastPulled = 0, lastConflicts = 0;
// Fält sparas när man lämnar dem (eller trycker Enter, byter bild eller stänger).
let edit = null, saving = 0, saveChain = Promise.resolve(), saved = null; // saved: { ids, round } efter senaste sparningen
let xmpState = { round: 0, pending: 0, error: null };

function targets() {
  const p = view[cur];
  if (mode === 'grid' && sel.size && !(sel.size === 1 && sel.has(p?.id))) return view.filter((photo) => sel.has(photo.id));
  return p ? [p] : [];
}

function togglePanel(persist = true) {
  panelOpen = !panelOpen;
  $('panel').hidden = !panelOpen;
  if (persist && !detail && !cinema) try { localStorage.setItem('panel', panelOpen ? 1 : 0); } catch { /* bara den här gången */ }
  applyFold();
  $('panel-toggle').setAttribute('aria-pressed', String(panelOpen));
  layout();
  schedulePanel();
}
$('panel-toggle').onclick = (e) => { togglePanel(); e.currentTarget.blur(); };

/// Ctrl+K: öppnar sidopanelen och sätter markören i nyckelordsfältet.
function showKeywords() {
  if (!panelOpen) togglePanel();
  const f = editForm.elements.keywords;
  if (!f.disabled) { f.focus(); f.select(); }
}
$('menu-keywords').onclick = showKeywords;
$('menu-info').onclick = cycleGridInfo;

function schedulePanel() {
  clearTimeout(panelTimer);
  if (!panelOpen) return;
  renderEdit();
  panelTimer = setTimeout(renderPanel, 120); // vänta tills bläddrandet stannar innan ExifTool frågas
}

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

function editChanges() {
  if (!edit) return [];
  const changes = [];
  for (const [field, previous] of edit.values) {
    const value = editForm.elements[field].value;
    if (value !== previous) changes.push([field, value]);
  }
  return changes;
}

/// Sparar det som skrivits och säger till om något ändå inte gick att spara.
async function pendingMetadata() {
  await saveEdit();
  if (!editChanges().length) return false;
  if (!panelOpen) togglePanel();
  fail('Metadata kunde inte sparas. Rätta fältet, eller tryck Esc i det för att ångra.');
  return true;
}

function saveEdit() {
  return save(edit, editChanges());
}

/// Sparar fälten på bilderna i `draft`, ett anrop i taget i den ordning de kom.
function save(draft, changes) {
  if (!changes.length || jobOpening) return saveChain;
  if (!draft.ids.length) { toast('Markera bilderna som texten ska sparas på.'); return saveChain; }
  // Landskoden följer landet, vare sig det kom från ortsförslaget eller skrevs för hand.
  const land = changes.find(([field]) => field === 'country');
  if (land && !changes.some(([field]) => field === 'country_code')) {
    const code = countryCode(land[1]);
    changes = [...changes, ['country_code', code]];
    if (draft === edit) editForm.elements.country_code.value = code;
  }
  const before = changes.map(([field]) => draft.values.get(field));
  for (const [field, value] of changes) draft.values.set(field, value); // så att inget sparas två gånger
  saving++;
  saved = null;
  saveChain = saveChain.then(async () => {
    let failed = false;
    for (const [i, [field, value]] of changes.entries()) {
      try {
        if (field === 'persons' && draft.mixed) {
          const old = splitNames(before[i] ?? ''), now = splitNames(value);
          await invoke('edit_persons', { ids: draft.ids, add: now.filter((n) => !old.includes(n)), remove: old.filter((n) => !now.includes(n)) });
        } else await invoke('set_text', { ids: draft.ids, field, value });
      }
      catch (err) {
        failed = draft.failed = true;
        draft.values.set(field, before[i]); // står kvar som osparad
        fail(`Inte sparat: ${err} Texten var: ${value}`, 15000);
      }
    }
    await refreshPhotos();
    const s = await invoke('xmp_status').catch(() => null);
    if (!failed) {
      saved = { ids: draft.ids.join(), round: s?.round ?? 0 };
      if (draft.ids.length > 1) toast(`Metadata sparad för ${draft.label}.`);
    }
    saving--;
    schedulePanel();
  });
  renderSaveState();
  const city = changes.find(([field]) => field === 'city');
  if (city) saveChain.then(() => suggestPlace(draft.ids.slice(), city[1].trim()));
  return saveChain;
}

let countryCodes;
/// ISO-koden för ett land skrivet på svenska, engelska eller programmets språk; tom om namnet är okänt.
function countryCode(name) {
  if (!countryCodes) {
    countryCodes = new Map([['usa', 'US'], ['england', 'GB'], ['holland', 'NL']]);
    const letters = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];
    for (const lang of ['sv', 'en', window.__lang ?? 'sv']) {
      const names = new Intl.DisplayNames([lang], { type: 'region', fallback: 'none' });
      for (const code of letters.flatMap((a) => letters.map((b) => a + b))) {
        const known = names.of(code);
        // Utgångna koder (UK, DD, BU) hoppas över, annars skriver de över de gällande.
        if (known && new Intl.Locale(`und-${code}`).region === code) countryCodes.set(known.toLocaleLowerCase(), code);
      }
    }
  }
  return countryCodes.get(name.trim().toLocaleLowerCase()) ?? '';
}

function renderSaveState() {
  const n = edit?.ids.length ?? 0, dirty = editChanges().length > 0;
  // Skrivet när synken gått ett helt varv efter sparningen och inget väntar.
  const writing = saved && !(xmpState.round >= saved.round + 2 && !xmpState.pending);
  const [text, cls] = saving ? ['Sparar …', 'busy']
    : dirty && edit.failed ? ['Inte sparat. Rätta fältet, eller tryck Esc i det.', 'dirty']
    : dirty ? [n > 1 ? `Sparas på ${n} bilder när du lämnar fältet` : 'Sparas när du lämnar fältet', 'dirty']
    : xmpState.error ? ['Inte skrivet till filen, se XMP längst ner', 'dirty']
    : xmpState.pending ? [`Skriver till filerna, ${xmpState.pending} kvar …`, 'busy']
    : writing ? ['Skriver till filen …', 'busy']
    : saved && saved.ids === edit?.ids.join() ? ['✓ Sparat i filen', 'done']
    : [n > 1 ? `Gäller ${n} bilder` : '', ''];
  const line = $('edit-scope');
  if (line.textContent !== text) line.textContent = text;
  line.className = cls;
}

function populateEditField(field, photos) {
  const vals = new Set(photos.map((p) => p[field] ?? ''));
  const input = editForm.elements[field];
  if (input.placeholder !== undefined) {
    input.dataset.ph ??= input.placeholder;
    input.placeholder = vals.size > 1 ? 'Olika värden, lämna tomt för att behålla' : input.dataset.ph;
  }
  input.value = vals.size === 1 ? [...vals][0] : '';
  if (field === 'persons') {
    // Olika namn på bilderna: de gemensamma visas, och ändringar läggs till eller tas bort en i taget.
    if (edit) edit.mixed = vals.size > 1;
    if (vals.size > 1) {
      const [first, ...rest] = [...vals].map(splitNames);
      input.value = first.filter((n) => rest.every((names) => names.includes(n))).join(', ');
    }
    renderPersons();
  }
  edit?.values.set(field, input.value);
}

function renderEdit() {
  const t = targets(), ids = t.map((p) => p.id);
  const same = edit && edit.ids.length === ids.length && ids.every((id, i) => id === edit.ids[i]);
  // Byter man bild med osparad text sparas den på de bilder den skrevs för.
  if (edit && !same) saveEdit();
  const previousPhoto = edit?.p.id;
  const p = t.find((photo) => photo === view[cur]) ?? t[0];
  if (!same) {
    $('city-suggest').hidden = true;
    edit = p ? { ids, p, values: new Map(), label: ids.length > 1 ? `${ids.length} markerade bilder` : p.name } : null;
    for (const f of TEXT_FIELDS) populateEditField(f, t);
  } else if (!saving) {
    edit.p = p;
    // Orörda fält följer katalogen även medan man skriver i ett annat (bildtexten sätts ihop i efterhand).
    for (const f of TEXT_FIELDS) {
      const input = editForm.elements[f];
      const busy = f === 'persons' ? personsBox.contains(document.activeElement) : input === document.activeElement;
      if (!busy && input.value === (edit.values.get(f) ?? '')) populateEditField(f, t);
    }
  }
  if (!edit || edit.p.id !== previousPhoto) {
    $('conflicts').replaceChildren();
    $('meta').replaceChildren();
  }
  $('panel-title').textContent = edit?.label ?? 'Ingen bild';
  $('edit-fields').disabled = !edit || jobOpening;
  renderSaveState();
}

// ---------- ortsförslag ----------
// Ett uppslag när orten är ifylld (inte medan man skriver). Fält som redan ändrats för hand lämnas.
async function suggestPlace(ids, name) {
  const box = $('city-suggest'), city = editForm.elements.city;
  box.hidden = true;
  box.replaceChildren();
  if (!name) return;
  const fields = ['province', 'country', 'country_code'];
  const stored = (f) => ids.map((id) => all.find((p) => p.id === id)?.[f] ?? '').join('|');
  const was = fields.map(stored), version = jobVersion;
  let found;
  try { found = await invoke('place_search', { name, lang: window.__lang ?? 'sv' }); } catch (err) { return toast(String(err)); }
  if (jobVersion !== version) return; // bildnumren gäller bara den mapp de togs i
  const current = () => city.value.trim() === name && edit?.ids.join() === ids.join();
  if (!current()) {
    // Man har hunnit till en annan bild: fyll ändå i där orten skrevs, om inget ändrats där under tiden.
    if (found.length === 1 && ids.every((id) => all.find((p) => p.id === id)?.city === name)) {
      save({ ids, values: new Map() }, fields.map((f, i) => [f, found[0][i + 1]]).filter(([f], i) => stored(f) === was[i]));
    }
    return;
  }
  const fill = (place, force) => {
    box.hidden = true;
    if (!current()) return;
    const changes = [];
    for (const [i, field] of fields.entries()) {
      const input = editForm.elements[field];
      if (!force && input.value !== (edit.values.get(field) ?? '')) continue;
      input.value = place[i + 1];
      changes.push([field, place[i + 1]]);
    }
    save(edit, changes); // bara ortsfälten, så att man kan skriva vidare i ett annat fält
  };
  if (found.length === 1) return fill(found[0], false);
  if (!found.length) return;
  box.append(el('span', 'muted', `Vilken ${name}?`), ...found.slice(0, 6).map((place) => {
    const b = el('button', '', [place[1], place[2]].filter(Boolean).join(', '));
    b.type = 'button';
    b.onclick = () => fill(place, true);
    return b;
  }));
  box.hidden = false;
}

editForm.oninput = () => { if (edit) edit.failed = false; renderEdit(); };
editForm.onchange = () => saveEdit();
// Enter sparar direkt (radbrytningar sparas ändå som mellanslag, se fields::normalize); Esc ångrar det oskrivna.
editForm.onkeydown = (e) => {
  if (!e.target.matches('input, textarea, select')) return;
  const person = personsBox.contains(e.target);
  if (e.key === 'Escape') {
    if (person) { editForm.elements.persons.value = edit?.values.get('persons') ?? ''; renderPersons(); renderSaveState(); }
    else e.target.value = edit?.values.get(e.target.name) ?? e.target.value;
  } else if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    saveEdit();
    if (person) personsBox.lastElementChild.focus(); // nästa namn direkt
  }
};
editForm.onsubmit = (e) => e.preventDefault();
// Byter man program eller stänger fönstret utan att ha lämnat fältet sparas det ändå.
window.addEventListener('blur', () => saveEdit());
window.__TAURI__.window?.getCurrentWindow?.().onCloseRequested(async () => {
  await Promise.race([saveEdit(), new Promise((r) => setTimeout(r, 3000))]);
});
$('file-meta').ontoggle = () => schedulePanel();

async function renderPanel() {
  if (jobOpening) return;
  const p = edit?.p, version = jobVersion;
  const current = () => panelOpen && !jobOpening && jobVersion === version && edit?.p.id === p?.id;
  const box = $('conflicts');
  box.replaceChildren();
  if (!p) { $('meta').replaceChildren(); return; }
  if (p.conflicts?.length) {
    let list = [];
    try { list = (await invoke('conflicts')).filter((c) => c.id === p.id); } catch { /* visas igen vid nästa uppdatering */ }
    if (!current()) return;
    if (list.length) box.append(el('p', 'muted', 'XMP-filen har ändrats utanför Urval, och samma fält har ändrats i Urval. Välj vilket värde som ska gälla: Urvals eget, eller det som står i filen.'));
    for (const c of list) {
      const d = el('div', 'conflict');
      const keep = el('button', '', 'Behåll Urvals'), take = el('button', '', 'Ta filens');
      keep.onclick = () => current() && resolveConflict(c, false);
      take.onclick = () => current() && resolveConflict(c, true);
      const row = el('div', 'row');
      row.append(keep, take);
      d.append(el('b', '', `Konflikt: ${FIELD_NAMES[c.field] ?? c.field}`), el('span', '', `Urval: ${c.ours || '(tomt)'}`), el('span', '', `XMP-filen: ${c.theirs || '(tomt)'}`), row);
      box.append(d);
    }
  }
  if (!$('file-meta').open) return; // filens alla taggar läses bara när de visas
  let m = metaCache.get(p.id);
  if (!m) {
    $('meta').textContent = 'Läser metadata…';
    try { m = await invoke('metadata', { id: p.id }); }
    catch (e) { if (current()) $('meta').textContent = `Kunde inte läsa metadata: ${e}`; return; }
    if (!current()) return;
    metaCache.set(p.id, m);
  }
  if (current()) renderMeta(m);
}

function renderMeta(m) {
  const q = $('meta-filter').value.trim().toLowerCase();
  const frag = document.createDocumentFragment();
  for (const [k, v] of m) {
    if (q && !k.toLowerCase().includes(q) && !String(v).toLowerCase().includes(q)) continue;
    frag.append(el('div', 'k', k), el('div', 'v', v));
  }
  $('meta').replaceChildren(frag);
}
$('meta-filter').oninput = () => { const m = metaCache.get(edit?.p.id); if (m) renderMeta(m); };

// Löser alla XMP-konflikter för de markerade bilderna på samma sätt: Urvals värden eller filens.
async function resolveSelected(keepTheirs) {
  if (jobOpening) return;
  const ids = new Set(targets().filter((p) => p.conflicts?.length).map((p) => p.id));
  let list = [];
  try { list = (await invoke('conflicts')).filter((c) => ids.has(c.id)); } catch (e) { fail(`Konflikterna kunde inte läsas: ${e}`); return; }
  try { for (const c of list) await invoke('resolve', { id: c.id, field: c.field, keepTheirs }); } catch (e) { fail(`Konflikten löstes inte: ${e}`); return; }
  await refreshPhotos();
  toast(`Löste ${list.length} ${list.length === 1 ? 'konflikt' : 'konflikter'}: ${keepTheirs ? 'XMP-filens' : 'Urvals'} värden gäller.`);
}

// Lightroom läser märkning och betyg ur XMP-filerna, så vänta tills Urval hunnit skriva dem innan bilderna öppnas.
async function openInLightroom(ids) {
  if (!ids.length || jobOpening) return;
  toast('Öppnar i Lightroom …');
  for (let i = 0; i < 20; i++) {
    const s = await invoke('xmp_status').catch(() => null);
    if (!s?.pending) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      const n = await invoke('open_in_lightroom', { ids, exe: localStorage.getItem('lightroom') });
      toast(`Skickade ${n} ${n === 1 ? 'bild' : 'bilder'} till Lightroom.`);
      return;
    } catch (e) {
      if (String(e) !== 'NO_LIGHTROOM') { fail(String(e)); return; }
      const exe = await window.__TAURI__.dialog.open({ title: 'Välj Lightroom.exe', filters: [{ name: 'Program', extensions: ['exe'] }] });
      if (!exe) return;
      localStorage.setItem('lightroom', exe);
    }
  }
}
$('lr-open').onclick = () => { $('lr-open').closest('details').open = false; openInLightroom(all.filter((p) => p.flag !== 'reject').map((p) => p.id)); };

async function resolveConflict(c, keepTheirs) {
  if (jobOpening) return;
  try { await invoke('resolve', { id: c.id, field: c.field, keepTheirs }); } catch (e) { fail(`Konflikten löstes inte: ${e}`); return; }
  await refreshPhotos();
}

/// Läser om märkning och text från katalogen (efter XMP-synk eller textändring) utan att ändra ordning eller markör.
async function refreshPhotos() {
  if (jobOpening) return;
  const version = jobVersion;
  let fresh;
  try { fresh = await invoke('photos'); } catch { return; }
  if (jobOpening || jobVersion !== version) return;
  const byId = new Map(fresh.map((p) => [p.id, p]));
  for (const p of all) Object.assign(p, byId.get(p.id) ?? {});
  renderGrid();
  status();
}

setInterval(async () => {
  if (!all.length) return;
  let s;
  try { s = await invoke('xmp_status'); } catch { return; }
  xmpState = s;
  renderSaveState();
  // Ramen runt bilderna som väntar på att skrivas; katalogen frågas bara när något kan vänta.
  if (s.pending || writing.size) {
    try { writing = new Set(await invoke('xmp_writing')); renderGrid(); } catch { /* nästa varv */ }
  }
  const b = $('xmp');
  b.className = `link${s.error ? ' err' : s.conflicts ? ' warn' : s.pending ? ' busy' : ''}`;
  b.textContent = s.error ? 'XMP: fel' : s.conflicts ? `XMP: ${s.conflicts} ${s.conflicts > 1 ? 'konflikter' : 'konflikt'}` : s.pending ? `Skriver till filer: ${s.pending} kvar` : 'XMP: sparat';
  b.title = s.error ?? '';
  if (s.pulled !== lastPulled || s.conflicts !== lastConflicts) {
    lastPulled = s.pulled;
    lastConflicts = s.conflicts;
    metaCache.clear();
    await refreshPhotos();
  }
}, 2000);

// Klick på XMP-status: visa felet, eller gå till första bilden med konflikt.
$('xmp').onclick = (e) => {
  e.currentTarget.blur();
  if (e.currentTarget.title) return fail(e.currentTarget.title);
  const i = view.findIndex((p) => p.conflicts?.length);
  if (i < 0) return;
  cur = i;
  sel = new Set([view[i].id]);
  if (!panelOpen) togglePanel();
  if (mode === 'grid') { ensureVisible(); renderGrid(); } else show();
  status();
};

let searchTimer = 0;
$('search').oninput = (e) => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => { filt.text = e.target.value.trim().toLowerCase(); paintFilterbar(); applyFilter(); }, 150);
};

$('cams-open').onclick = async (e) => {
  e.currentTarget.blur();
  let list;
  try { list = await invoke('cameras'); } catch (err) { fail(err); return; }
  const rows = $('cams-rows');
  rows.replaceChildren();
  for (const c of list) {
    const tr = document.createElement('tr');
    const inp = el('input');
    Object.assign(inp, { type: 'number', step: '0.1', value: String(c.offset_ms / 1000) });
    inp.dataset.id = c.id;
    inp.dataset.orig = c.offset_ms;
    inp.setAttribute('aria-label', `Korrigering för ${c.name || 'okänd kamera'} i sekunder`);
    const td = el('td');
    td.append(inp);
    tr.append(el('td', '', c.name || 'Okänd kamera'), el('td', '', String(c.files)), td);
    rows.append(tr);
  }
  $('cams').showModal();
};

$('cams').addEventListener('close', async () => {
  if ($('cams').returnValue !== 'apply') return;
  let latest = null;
  for (const inp of $('cams-rows').querySelectorAll('input')) {
    const ms = Math.round(parseFloat(inp.value || '0') * 1000);
    if (Number.isFinite(ms) && ms !== +inp.dataset.orig) {
      try { latest = await invoke('set_offset', { camera: +inp.dataset.id, ms }); } catch (err) { fail(`Korrigeringen sparades inte: ${err}`); }
    }
  }
  if (latest) { all = latest; applyFilter(); } // ny ordning; markören står kvar på samma bild
});

// ---------- namnbyte (steg 5) ----------
let renTimer = 0, renOk = false;
// Kund, projekt och de andra valen i "Kund, projekt och datum" sparas mellan gångerna.
const REN_FIELDS = { client: 'ren-client', project: 'ren-project', known: 'ren-known', ext: 'ren-ext', sep: 'ren-sep', datefmt: 'ren-datefmt', digits: 'ren-digits' };
const REN_CHECKS = { detect: 'ren-detect', restart: 'ren-restart', bClient: 'ren-b-client', bProject: 'ren-b-project', bJob: 'ren-b-job', bDate: 'ren-b-date' };
try {
  const saved = JSON.parse(localStorage.getItem('urval.rename') || '{}');
  for (const [k, id] of Object.entries(REN_FIELDS)) if (saved[k] !== undefined) $(id).value = saved[k];
  for (const [k, id] of Object.entries(REN_CHECKS)) if (saved[k] !== undefined) $(id).checked = saved[k];
  if (saved.template) $('ren-template').value = saved.template;
} catch { /* sparade värden är bara en bekvämlighet */ }
const renSave = () => localStorage.setItem('urval.rename', JSON.stringify({
  ...Object.fromEntries(Object.entries(REN_FIELDS).map(([k, id]) => [k, $(id).value])),
  ...Object.fromEntries(Object.entries(REN_CHECKS).map(([k, id]) => [k, $(id).checked])),
  template: $('ren-template').value,
}));
// Markerade bilder när namnbytet öppnades med flera markerade; annars hela mappen.
let renIds = null, renScope = null;
const renArgs = () => ({
  ids: renIds,
  template: $('ren-template').value,
  start: Math.max(0, parseInt($('ren-start').value || '1', 10) || 0),
  opts: {
    client: $('ren-client').value.trim(),
    project: $('ren-project').value.trim(),
    knownClients: $('ren-known').value.split(',').map((s) => s.trim()).filter(Boolean),
    detectClients: $('ren-detect').checked,
    extCase: $('ren-ext').value,
    restartNumbering: $('ren-restart').checked,
  },
});
$('ren-build').onclick = () => {
  const sep = $('ren-sep').value;
  const parts = [];
  if ($('ren-b-client').checked) parts.push('{kund}');
  if ($('ren-b-project').checked) parts.push('{projekt}');
  if ($('ren-b-job').checked) parts.push('{jobb}');
  if ($('ren-b-date').checked) parts.push(`{datum:${$('ren-datefmt').value || 'YYMMDD'}}`);
  parts.push(`{löpnr:${$('ren-digits').value}}`);
  $('ren-template').value = parts.join(sep);
  // Numreringen börjar om per dag och kund, som i Dateshelf.
  $('ren-restart').checked = true;
  $('ren-template').dispatchEvent(new Event('input'));
};

for (const b of document.querySelectorAll('#ren-chips button')) {
  b.onclick = () => {
    const i = $('ren-template');
    const from = i.selectionStart ?? i.value.length;
    i.setRangeText(b.dataset.v, from, i.selectionEnd ?? from, 'end');
    i.focus();
    i.dispatchEvent(new Event('input'));
  };
}
async function renPreview() {
  let p;
  try { p = await invoke('rename_preview', renArgs()); } catch (e) {
    renOk = false;
    $('ren-run').disabled = true;
    $('ren-summary').textContent = String(e);
    $('ren-example').hidden = true;
    $('ren-list').replaceChildren();
    $('ren-problems').replaceChildren();
    return;
  }
  $('ren-interrupted').hidden = !p.interrupted;
  $('ren-undo').disabled = !p.can_undo || p.interrupted;
  renOk = p.problems.length === 0 && p.total > 0 && !p.interrupted;
  $('ren-run').disabled = !renOk;
  // Ett verkligt exempel: bilden du står på (annars den första) med sitt nya namn, och sidofilen som följer med.
  const mine = p.moves.find(([from, , sidecar]) => !sidecar && from === view[cur]?.name) ?? p.moves.find(([, , sidecar]) => !sidecar);
  $('ren-example').hidden = !mine;
  if (mine) {
    const stem = (s) => s.replace(/\.[^.]*$/, '');
    const follow = p.moves.filter(([from, , sidecar]) => sidecar && stem(from) === stem(mine[0])).map(([, to]) => to);
    $('ren-example').replaceChildren('Exempel: ', el('span', '', mine[0]), ' → ', el('b', '', mine[1]));
    if (follow.length) $('ren-example').append(el('br'), `och sidofilen ${follow.join(', ')}`);
  }
  $('ren-summary').textContent = `${p.assets} bilder, ${p.total} filer får nytt namn${p.unchanged ? `, ${p.unchanged} heter redan så` : ''}${p.total > p.moves.length ? ` (visar de första ${p.moves.length})` : ''}.`;
  $('ren-problems').replaceChildren(...p.problems.slice(0, 20).map((x) => el('li', '', x)));
  $('ren-list').replaceChildren(...p.moves.map(([from, to, sidecar]) => {
    const row = el('div', sidecar ? 'sidecar' : '');
    row.append(el('span', '', from), el('span', '', '→'), el('span', '', to));
    return row;
  }));
}

for (const id of ['ren-template', 'ren-start', ...Object.values(REN_FIELDS), ...Object.values(REN_CHECKS)]) {
  $(id).addEventListener(id.startsWith('ren-b-') || id === 'ren-sep' || id === 'ren-datefmt' || id === 'ren-digits' ? 'change' : 'input', () => { renSave(); clearTimeout(renTimer); renTimer = setTimeout(renPreview, 200); });
}
// Kryssrutor och listor ger change, inte input, i alla webbläsare; båda lyssnas på för säkerhets skull.
for (const id of [...Object.values(REN_CHECKS), 'ren-ext']) $(id).addEventListener('change', () => { renSave(); clearTimeout(renTimer); renTimer = setTimeout(renPreview, 200); });

// Namnbytet gäller de markerade bilderna (en eller flera), eller hela mappen när inget är markerat.
function openRename() {
  const t = targets();
  renScope = t.length ? t.map((p) => p.id) : null;
  $('ren-open').click();
}

$('ren-open').onclick = (e) => {
  e.currentTarget.blur();
  if (!all.length) return toast('Öppna ett jobb först');
  renIds = renScope;
  renScope = null;
  $('ren-scope').hidden = !renIds;
  if (renIds) $('ren-scope').textContent = renIds.length === 1 ? 'Gäller den markerade bilden. Övriga bilder byter inte namn.' : `Gäller de ${renIds.length} markerade bilderna. Övriga bilder byter inte namn.`;
  $('ren').showModal();
  renPreview();
};

async function renApply(action) {
  for (const b of $('ren').querySelectorAll('button')) b.disabled = true;
  $('ren-summary').textContent = action === 'run' ? 'Byter namn…' : 'Arbetar…';
  try {
    const keep = view[cur]?.id;
    all = await invoke('rename_apply', { action, ...renArgs() });
    pre.clear(); fulls.clear();
    metaCache.clear();
    applyFilter();
    const i = view.findIndex((p) => p.id === keep);
    if (i >= 0) { cur = i; status(); }
    toast(action === 'run' ? 'Namnbytet är klart' : action === 'undo' ? 'Namnbytet är ångrat' : action === 'resume' ? 'Det avbrutna namnbytet är slutfört' : 'Det avbrutna namnbytet är tillbakarullat');
  } catch (err) {
    fail(`Namnbytet: ${err}`);
  }
  for (const b of $('ren').querySelectorAll('button')) b.disabled = false;
  await renPreview();
}

$('ren-run').onclick = () => renOk && renApply('run');
$('ren').addEventListener('keydown', (e) => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && renOk) { e.preventDefault(); renApply('run'); } });
$('ren-undo').onclick = () => renApply('undo');
$('ren-resume').onclick = () => renApply('resume');
$('ren-rollback').onclick = () => renApply('rollback');

// ---------- export (steg 6) ----------
let expTimer = 0, expCheck = 0, expOk = false, expBusy = false;
let expSelectedIds = [], expVisibleIds = [];
const expIds = () => $('exp-sel').checked ? expSelectedIds : expVisibleIds;
const expSocialPreset = () => expTarget() || $('exp-profile').value ? '' : $('exp-social').value;
const expArgs = () => ({
  ids: expIds(),
  dest: $('exp-dest').value,
  original: $('exp-mode').value === 'original',
  socialPreset: expSocialPreset(),
  size: +$('exp-size').value,
  quality: Math.min(100, Math.max(1, parseInt($('exp-quality').value || '90', 10) || 90)),
  watermark: $('exp-watermark').checked,
  profile: $('exp-profile').value,
  correction: $('exp-correct').value,
});
let expProfiles = [], expDests = [], expSocialPresets = [];
// Tom = export till en mapp; annars namnet på en mottagare (uppladdning via kön).
const expTarget = () => $('exp-target').value;
const sendArgs = () => ({ ...expArgs(), destination: expTarget(), resend: $('exp-resend').checked });

function updateExportButton(n = expIds().length) {
  const t = expTarget();
  const count = n ? ` ${n} ${n === 1 ? 'bild' : 'bilder'}` : '';
  $('exp-run').textContent = t ? `Skicka${count} till ${t}` : `Exportera${count}`;
}

function expTargetChanged() {
  const t = expTarget(), d = expDests.find((x) => x.name === t);
  $('exp-dest-row').hidden = !!t;
  $('exp-resend-row').hidden = !t;
  $('exp-title').textContent = t ? `Skicka till ${t}` : 'Exportera';
  expSocialChanged();
  updateExportButton();
  if (d?.profile && expProfiles.some((p) => p.name === d.profile)) {
    $('exp-profile').value = d.profile;
    $('exp-profile').dispatchEvent(new Event('change'));
  }
}
$('exp-target').addEventListener('change', expTargetChanged);

function expSocialChanged() {
  const preset = expSocialPresets.find((item) => item.id === expSocialPreset());
  const restricted = !!expTarget() || !!$('exp-profile').value;
  $('exp-social-row').hidden = !!expTarget();
  $('exp-social').disabled = restricted;
  $('exp-social-note').hidden = !preset;
  $('exp-manual-help').hidden = !!preset;
  for (const id of ['exp-mode', 'exp-size', 'exp-quality']) $(id).closest('label').hidden = !!preset;
  if (!preset) return;
  const dimensions = preset.width
    ? `${preset.width} × ${preset.height} px, centrerad beskärning`
    : preset.max_edge ? `Långsida högst ${preset.max_edge} px, hela bilden` : 'Full storlek, hela bilden';
  const limit = preset.max_bytes ? `, högst ${preset.max_bytes / 1_000_000} MB per bild` : '';
  $('exp-social-note').textContent = `JPEG i sRGB. ${dimensions}${limit}. Metadata tas bort. ${preset.note}`;
  $('exp-social-note').title = preset.source;
}
$('exp-social').addEventListener('change', expSocialChanged);

async function expPreview() {
  const checkId = ++expCheck;
  expOk = false;
  $('exp-run').disabled = true;
  $('exp-size').disabled = $('exp-quality').disabled = $('exp-mode').value === 'original';
  let p;
  try { p = await (expTarget() ? invoke('send_preview', sendArgs()) : invoke('export_preview', expArgs())); }
  catch (e) { if (checkId === expCheck) $('exp-summary').textContent = String(e); return; }
  if (checkId !== expCheck) return;
  const errors = p.issues.filter((i) => i.error).length, warns = p.issues.length - errors;
  expOk = p.problems.length === 0 && errors === 0 && p.files > 0;
  updateExportButton(expOk ? p.photos : undefined);
  $('exp-run').disabled = !expOk || expBusy;
  const check = $('exp-profile').value ? ` Kontroll mot mottagaren: ${errors ? `${errors} fel` : 'inga fel'}${warns ? `, ${warns} varningar` : ''}.` : '';
  const skipped = p.skipped ? ` ${p.skipped} är redan skickade dit och hoppas över.` : '';
  $('exp-summary').textContent = p.files ? `${p.photos} ${p.photos === 1 ? 'bild' : 'bilder'}, ${p.files} ${p.files === 1 ? 'fil' : 'filer'}.${check}${skipped}` : skipped.trim();
  const items = [
    ...p.problems.map((x) => (x === 'ange en leveransmapp' ? el('li', 'hint', 'Ange en leveransmapp.') : el('li', '', x))),
    ...p.issues.filter((i) => i.error).map((i) => el('li', '', `${i.file}: ${i.message}`)),
    ...p.issues.filter((i) => !i.error).map((i) => el('li', 'warn', `${i.file}: ${i.message}`)),
  ];
  $('exp-problems').replaceChildren(...items.slice(0, 30));
}

// En profil sätter format, storlek och kvalitet; de kan ändras efteråt.
$('exp-profile').addEventListener('change', () => {
  expSocialChanged();
  const pr = expProfiles.find((x) => x.name === $('exp-profile').value);
  $('exp-profile-note').hidden = !pr;
  if (!pr) return;
  $('exp-profile-note').textContent = pr.note + (pr.min_edge ? ` Minst ${pr.min_edge} px på långsidan.` : '');
  $('exp-mode').value = pr.format === 'original' ? 'original' : 'jpeg';
  const size = $('exp-size'), v = String(pr.max_edge || 0);
  if (![...size.options].some((o) => o.value === v)) size.append(new Option(`${v} px`, v));
  size.value = v;
  if (pr.quality) $('exp-quality').value = pr.quality;
});

for (const id of ['exp-dest', 'exp-mode', 'exp-size', 'exp-quality', 'exp-sel', 'exp-view', 'exp-profile', 'exp-social', 'exp-correct', 'exp-target', 'exp-resend']) {
  $(id).addEventListener(['exp-dest', 'exp-quality', 'exp-correct'].includes(id) ? 'input' : 'change', () => {
    expCheck++;
    expOk = false;
    $('exp-run').disabled = true;
    updateExportButton();
    clearTimeout(expTimer);
    expTimer = setTimeout(expPreview, 200);
  });
}

// ---------- Krasch-rapport ----------
// Efter en krasch ligger en rapport (stacktrace) kvar; vid nästa start kan den skickas som ärende i appens GitHub-repo.
async function offerCrashReport() {
  let report;
  try { report = await invoke('crash_report'); } catch { return; }
  if (!report || document.querySelector('dialog[open]')) return;
  $('crash-text').value = report;
  $('crash-dlg').showModal();
}
$('crash-close').onclick = () => { invoke('crash_clear').catch(() => {}); $('crash-dlg').close(); };
$('crash-dlg').addEventListener('cancel', () => invoke('crash_clear').catch(() => {}));
$('crash-send').onclick = async () => {
  const version = await window.__TAURI__.app?.getVersion?.().catch(() => '?') ?? '?';
  const note = $('crash-note').value.trim();
  const report = $('crash-text').value;
  const head = `${note ? `${note}\n\n` : ''}Urval ${version}, ${navigator.userAgent}\n\n`;
  const body = (r) => `${head}\`\`\`\n${r}\n\`\`\``;
  const url = (r) => `https://github.com/joachimjohansson/urval/issues/new?title=${encodeURIComponent(`Krasch i Urval ${version}`)}&body=${encodeURIComponent(body(r))}`;
  let r = report;
  while (url(r).length > 7000 && r.length > 200) r = `${r.slice(0, Math.floor(r.length * 0.8))}\n… (avkortad)`;
  try { await invoke('open_issue_url', { url: url(r) }); } catch (err) { return fail(`Kunde inte öppna webbläsaren: ${err}`); }
  invoke('crash_clear').catch(() => {});
  $('crash-dlg').close();
};

// ---------- Uppdatering från GitHub ----------
// Appen frågar GitHub Releases efter en nyare version (signerad; publik nyckel i tauri.conf.json) och installerar den
// först när man säger till. En automatisk koll vid varje start, och inte under tester (--bench, --click).
let pendingUpdate = null, updating = false;
async function checkUpdate(manual) {
  const updater = window.__TAURI__.updater;
  if (!updater) return manual && toast('Uppdatering finns inte i den här versionen.');
  let u;
  try { u = await updater.check(); } catch (err) {
    // Ansiktsbygget har med flit ingen uppdaterare (se main.rs).
    if (String(err).includes('plugin updater not found')) return checkInstaller(manual);
    return manual && fail(`Kunde inte söka efter uppdatering: ${err}`);
  }
  if (!u) return manual && toast('Du har den senaste versionen.');
  pendingUpdate = u;
  $('update-text').textContent = `Version ${u.version} finns (du har ${u.currentVersion}).${u.body ? ` ${u.body}` : ''}`;
  $('update-progress').hidden = true; $('update-status').textContent = '';
  $('update-install').disabled = false; $('update-close').disabled = false;
  if (!document.querySelector('dialog[open]')) $('update-dlg').showModal();
  else if (manual) toast(`Version ${u.version} finns. Stäng dialogen och sök igen.`);
}
// Det egna bygget: en nyare installationsfil i en mapp som användaren valt en gång.
async function checkInstaller(manual, choose) {
  let dir = localStorage.getItem('installer-folder');
  if (choose || !dir) {
    if (!manual) return;
    const picked = await chooseFolder('Välj mappen där installationsfilerna läggs', dir || '');
    if (!picked) return;
    localStorage.setItem('installer-folder', dir = picked);
  }
  let version = null, problem = '';
  try { version = await invoke('newer_installer', { dir, show: false }); } catch (err) { problem = String(err); }
  if (!manual && !version) return;
  if (document.querySelector('dialog[open]')) return manual && toast(version ? `Version ${version} finns. Stäng dialogen och sök igen.` : 'Stäng dialogen och sök igen.');
  pendingUpdate = null;
  $('update-title').textContent = version ? 'Ny version' : 'Uppdatering';
  $('update-text').textContent = problem ? `Kunde inte läsa mappen: ${problem}`
    : version ? `Version ${version} finns i ${dir}. Stäng Urval innan du kör filen, och vänta först tills inget skrivs till bildfilerna.`
      : `Ingen nyare installationsfil i ${dir}.`;
  $('update-progress').hidden = true; $('update-status').textContent = '';
  $('update-folder').hidden = false;
  $('update-install').hidden = !version; $('update-install').textContent = 'Visa filen'; $('update-install').disabled = false;
  $('update-close').disabled = false; $('update-close').textContent = version ? 'Senare' : 'Stäng';
  $('update-dlg').showModal();
}
$('update-folder').onclick = () => { $('update-dlg').close(); checkInstaller(true, true); };
$('update-check').onclick = (e) => { e.currentTarget.blur(); checkUpdate(true); };
$('update-close').onclick = () => { if (!updating) $('update-dlg').close(); };
$('update-dlg').addEventListener('cancel', (e) => { if (updating) e.preventDefault(); });
$('update-install').onclick = async () => {
  if (!pendingUpdate) return invoke('newer_installer', { dir: localStorage.getItem('installer-folder'), show: true }).catch((err) => { $('update-status').textContent = String(err); });
  if (dngRunning || expBusy || jobOpening) return ($('update-status').textContent = 'Vänta tills konverteringen, exporten eller mappöppningen är klar.');
  updating = true;
  $('update-install').disabled = true; $('update-close').disabled = true;
  const bar = $('update-progress');
  bar.hidden = false; bar.removeAttribute('value'); $('update-status').textContent = 'Hämtar …';
  let total = 0, got = 0;
  try {
    await pendingUpdate.downloadAndInstall((ev) => {
      if (ev.event === 'Started') total = ev.data.contentLength || 0;
      else if (ev.event === 'Progress') { got += ev.data.chunkLength; if (total) { bar.max = total; bar.value = got; } $('update-status').textContent = `Hämtar … ${mb(got)}${total ? ` av ${mb(total)}` : ''}`; }
      else if (ev.event === 'Finished') $('update-status').textContent = 'Installerar; Urval startar om …';
    });
  } catch (err) {
    updating = false;
    $('update-status').textContent = `Uppdateringen misslyckades: ${err}`;
    $('update-install').disabled = false; $('update-close').disabled = false;
  }
};
function autoCheckUpdate() {
  checkUpdate(false);
}

// ---------- DNG ----------
const mb = (b) => (b >= 1e9 ? `${(b / 1e9).toFixed(2)} GB` : `${Math.round(b / 1e6)} MB`);
let dngIds = [], dngRunning = false;
function dngSaved(before, after) {
  if (!before) return '';
  const pct = Math.round(Math.abs(1 - after / before) * 100);
  return after <= before ? `Sparat: ${mb(before - after)} (${mb(before)} → ${mb(after)}, ${pct} % mindre)` : `Blev större: ${mb(after - before)} (${mb(before)} → ${mb(after)}, ${pct} % större)`;
}
$('dng-open').onclick = async (e) => {
  e.currentTarget.blur();
  if (jobOpening || await pendingMetadata()) return;
  const targets = sel.size > 1 ? view.filter((p) => sel.has(p.id)) : view;
  dngIds = targets.map((p) => p.id);
  let n, bytes;
  try { [n, bytes] = await invoke('dng_plan', { ids: dngIds }); } catch (err) { return fail(err); }
  $('dng-how').textContent = `${settings.dngLossy ? 'förlustig komprimering' : 'förlustfritt'}, förhandsvisning ${settings.dngPreview === 'full' ? 'i full storlek' : 'mellanstor'}`;
  if (!n) return toast('Inga RAW-filer att konvertera bland bilderna som visas (DNG-filer hoppas över).');
  // Förlustfri DNG blev 51–102 % av originalet i provet (Fuji runt 60 %, Canon runt 85 %); en grov uppskattning.
  $('dng-summary').textContent = `${n} ${n > 1 ? 'RAW-filer' : 'RAW-fil'} bland ${sel.size > 1 ? 'de markerade' : 'bilderna som visas'}, totalt ${mb(bytes)}. Okomprimerade RAW (t.ex. Fuji) blir ofta 35–50 % mindre; redan komprimerade (CR3, NEF) kan bli större.`;
  $('dng-run').hidden = true; $('dng-problems').replaceChildren(); $('dng-saved').textContent = ''; $('dng-status').textContent = '';
  $('dng-go').hidden = false; $('dng-go').disabled = false; $('dng-stop').hidden = true; $('dng-close').textContent = 'Avbryt'; $('dng-close').hidden = false;
  $('dng').showModal();
};
$('dng-go').onclick = async () => {
  dngRunning = true;
  $('dng-go').hidden = true; $('dng-stop').hidden = false; $('dng-stop').disabled = false; $('dng-close').hidden = true;
  $('dng-run').hidden = false; $('dng-progress').value = 0;
  let r;
  try { r = await invoke('dng_convert', { ids: dngIds, previewFull: settings.dngPreview === 'full', lossy: settings.dngLossy }); } catch (err) { r = { converted: 0, bytes_before: 0, bytes_after: 0, stopped: 0, problems: [String(err)] }; }
  dngRunning = false;
  $('dng-status').textContent = `Klart: ${r.converted} konverterade${r.stopped ? `, ${r.stopped} kvar (stoppad)` : ''}${r.problems.length ? `, ${r.problems.length} med problem` : ''}. Originalen ligger i RAW-original.`;
  $('dng-saved').textContent = dngSaved(r.bytes_before, r.bytes_after);
  $('dng-problems').replaceChildren(...r.problems.map((m) => Object.assign(document.createElement('li'), { textContent: m })));
  $('dng-stop').hidden = true; $('dng-close').hidden = false; $('dng-close').textContent = 'Stäng';
  if (r.converted) await openJob($('dir').value);
};
$('dng-stop').onclick = (e) => { e.currentTarget.disabled = true; $('dng-status').textContent = 'Stoppar när omgången som pågår är klar …'; invoke('dng_stop'); };
$('dng-close').onclick = () => $('dng').close();
// Esc stänger inte dialogen medan konverteringen pågår; Stoppa är vägen ut.
$('dng').addEventListener('cancel', (e) => { if (dngRunning) e.preventDefault(); });
window.__TAURI__.event.listen('dng-progress', (e) => {
  const p = e.payload;
  $('dng-progress').max = p.total || 1; $('dng-progress').value = p.done;
  if (p.current && !$('dng-stop').disabled) $('dng-status').textContent = `${p.done + 1} av ${p.total}: ${p.current}`;
  $('dng-saved').textContent = dngSaved(p.bytes_before, p.bytes_after);
});

$('exp-open').onclick = () => {
  if (!jobVersion) return toast('Öppna ett jobb först');
  if (!view.length || jobOpening) return toast('Det finns inga bilder att exportera i den här vyn.');
  if (expBusy) return toast('En export pågår redan.');
  expSelectedIds = (mode === 'loupe' || sel.size ? targets() : []).map((p) => p.id);
  expVisibleIds = view.map((p) => p.id);
  const n = expSelectedIds.length;
  $('exp-sel-label').textContent = mode === 'loupe' ? 'Aktiv bild (1)' : `Markerade (${n})`;
  $('exp-view-label').textContent = `Alla som visas (${expVisibleIds.length})`;
  $('exp-sel').disabled = n === 0;
  (n ? $('exp-sel') : $('exp-view')).checked = true;
  expCheck++;
  expOk = false;
  $('exp-run').disabled = true;
  updateExportButton();
  clearTimeout(expTimer);
  $('exp-progress').hidden = true;
  $('exp').showModal();
  const socialPresets = invoke('social_presets').catch((e) => { fail(`Snabbinställningarna kunde inte läsas: ${e}`); return []; });
  Promise.all([invoke('profiles'), invoke('destinations'), socialPresets]).then(([ps, ds, presets]) => {
    expProfiles = ps;
    expDests = ds;
    expSocialPresets = presets;
    const social = $('exp-social'), keepSocial = social.value;
    const groups = new Map();
    for (const item of expSocialPresets) {
      if (!groups.has(item.platform)) groups.set(item.platform, []);
      groups.get(item.platform).push(new Option(`${item.platform} – ${item.placement}`, item.id));
    }
    social.replaceChildren(new Option('Egen export', ''), ...[...groups].map(([platform, options]) => {
      const group = document.createElement('optgroup');
      group.label = platform;
      group.append(...options);
      return group;
    }));
    social.value = expSocialPresets.some((item) => item.id === keepSocial) ? keepSocial : '';
    const s = $('exp-profile'), keep = s.value;
    s.replaceChildren(new Option('Ingen profil', ''), ...ps.map((p) => new Option(p.name, p.name)));
    s.value = ps.some((p) => p.name === keep) ? keep : '';
    const t = $('exp-target'), keepT = t.value;
    t.replaceChildren(new Option('Mapp på datorn', ''), ...ds.map((d) => new Option(d.name, d.name)));
    t.value = ds.some((d) => d.name === keepT) ? keepT : '';
    expTargetChanged();
  }).catch((e) => fail(`Profiler eller mottagare kunde inte läsas: ${e}`)).finally(expPreview);
};

window.__TAURI__.event.listen('export-progress', (e) => {
  const [done, total] = e.payload;
  Object.assign($('exp-progress'), { max: total, value: done, hidden: false });
  $('exp-summary').textContent = `Exporterar ${done} av ${total} …`;
});

$('exp-run').onclick = async () => {
  if (!expOk || expBusy) return;
  expBusy = true;
  $('exp-run').disabled = true;
  if (expTarget()) {
    try {
      const [queued, errors] = await invoke('send_run', sendArgs());
      $('exp-summary').textContent = `${queued} filer köade till ${expTarget()}. Sändningen fortsätter i bakgrunden; följ den under Sändning i statusraden.`;
      $('exp-problems').replaceChildren(...errors.slice(0, 20).map((x) => el('li', '', x)));
      $('exp-progress').hidden = true;
      queuePoll();
    } catch (err) {
      $('exp-summary').textContent = `Sändningen förbereddes inte: ${err}`;
    }
    expBusy = false;
    expOk = false;
    return;
  }
  try {
    const r = await invoke('export_run', expArgs());
    const extra = [r.decoded_raw ? `${r.decoded_raw} RAW-avkodade` : '', r.errors.length ? `${r.errors.length} fel` : ''].filter(Boolean).join(', ');
    $('exp-summary').textContent = `Klart: ${r.exported} filer exporterade${extra ? ` (${extra})` : ''}.`;
    $('exp-problems').replaceChildren(...[...r.errors, ...r.warnings].slice(0, 20).map((x) => el('li', '', x)));
  } catch (err) {
    $('exp-summary').textContent = `Exporten avbröts: ${err}`;
  }
  expBusy = false;
  expOk = false; // samma export igen skulle krocka med filerna som nu finns; användaren ändrar först
};

// ---------- uppladdning (steg 9) ----------
const STATE_NAMES = { queued: 'i kö', sending: 'skickas', sent: 'skickad', failed: 'fel' };
const clock = (ms) => new Date(ms).toLocaleString(window.__lang === 'sv' ? 'sv-SE' : window.__lang || 'sv-SE', { dateStyle: 'short', timeStyle: 'short' });

async function queuePoll() {
  if (!all.length) return;
  let s;
  try { s = await invoke('queue_status'); } catch { return; }
  const b = $('queue');
  b.hidden = !(s.active || s.failed || s.sent || s.error);
  b.className = `link${s.failed || s.error ? ' err' : ''}`;
  b.textContent = s.failed ? `Sändning: ${s.failed} fel` : s.active ? `Sändning: ${s.active} kvar` : s.error ? 'Sändning: fel' : `Sändning: ${s.sent} skickade`;
  b.title = s.error ?? '';
  if ($('q').open) renderQueue();
}
setInterval(queuePoll, 2000);

const shareLinks = new Map(); // mapp → länk, så att en visad länk står kvar när listan ritas om

async function renderQueue() {
  let es;
  try { es = await invoke('queue_entries'); } catch (e) { $('q-summary').textContent = String(e); return; }
  const n = (st) => es.filter((e) => e.state === st).length;
  $('q-summary').textContent = es.length ? `${n('queued') + n('sending')} kvar, ${n('failed')} med fel, ${n('sent')} skickade.` : 'Inget har skickats från det här jobbet.';
  // En okänd värdnyckel per mottagare: visa fingeravtrycket och låt dig bekräfta det.
  const keys = new Map();
  for (const e of es) if (e.state === 'failed' && e.host_key) keys.set(`${e.dest}\n${e.host_key}`, e);
  $('q-trust').replaceChildren(...[...keys.values()].map((e) => {
    const d = el('div', 'conflict');
    const btn = el('button', '', 'Lita på servern');
    btn.type = 'button';
    btn.onclick = async () => {
      try { await invoke('queue_action', { action: 'trust', ids: [], dest: e.dest, fingerprint: e.host_key }); } catch (err) { fail(String(err)); }
      renderQueue();
    };
    const fp = el('code', '', e.host_key);
    const row = el('div', 'row');
    row.append(btn);
    d.append(el('b', '', `${e.dest}: bekräfta serverns värdnyckel`), el('span', '', e.error ?? ''), fp, el('span', 'muted', 'Jämför fingeravtrycket med det serverns ägare har gett dig innan du litar på det.'), row);
    return d;
  }));
  // Delningslänk per Drive-mapp som det här jobbet har skickat till.
  let drives = new Set();
  try { drives = new Set((await invoke('destinations')).filter((d) => ['gdrive', 'dropbox', 'box', 'onedrive'].includes(d.protocol)).map((d) => d.name)); } catch { /* bara länkarna saknas */ }
  const folders = new Map();
  for (const e of es) if (e.state === 'sent' && drives.has(e.dest)) folders.set(`${e.dest}\n${e.remote.split('/').slice(0, -1).join('/')}`, e);
  $('q-links').replaceChildren(...[...folders.keys()].map((k) => {
    const [dest, dir] = k.split('\n');
    const row = el('div', 'row');
    const btn = el('button', '', 'Delningslänk…');
    btn.type = 'button';
    const out = el('input');
    out.readOnly = true;
    out.hidden = true;
    out.className = 'grow';
    if (shareLinks.has(k)) { out.value = shareLinks.get(k); out.hidden = false; }
    btn.onclick = async () => {
      if (!await confirm(`Alla som har länken kan se bilderna i ${dir || 'Min enhet'} i ${dest}. Skapa länken?`)) return;
      btn.disabled = true;
      try {
        out.value = await invoke('share_link', { dest, dir });
        shareLinks.set(k, out.value);
        out.hidden = false;
        out.select();
        await navigator.clipboard.writeText(out.value).then(() => toast('Länken är kopierad.'), () => {});
      } catch (err) { fail(String(err)); }
      btn.disabled = false;
    };
    row.append(el('span', '', `${dest}: ${dir || 'Min enhet'}`), btn, out);
    return row;
  }));
  const cells = [el('div', 'h', 'Status'), el('div', 'h', 'Bild'), el('div', 'h', 'Mottagare'), el('div', 'h', 'Var / fel')];
  for (const e of es.slice(0, 300)) {
    const when = e.sent_at ? clock(e.sent_at) : e.state === 'queued' && e.next_try > Date.now() ? `nytt försök ${clock(e.next_try)}` : '';
    cells.push(
      el('div', e.state, `${STATE_NAMES[e.state] ?? e.state}${e.resend ? ' (omsänd)' : ''}`),
      el('div', '', e.name),
      el('div', '', e.dest),
      el('div', e.state === 'sent' ? '' : 'err', [e.state === 'sent' ? e.remote : e.error ?? '', when].filter(Boolean).join(' · ')),
    );
  }
  $('q-list').replaceChildren(...cells);
  $('q-retry').disabled = !es.some((e) => e.state === 'failed' || (e.state === 'queued' && e.next_try > Date.now()));
}

$('queue').onclick = (e) => {
  e.currentTarget.blur();
  $('q').showModal();
  renderQueue();
};
$('q-retry').onclick = async () => {
  try { await invoke('queue_action', { action: 'retry', ids: [], dest: '', fingerprint: '' }); } catch (e) { fail(String(e)); }
  renderQueue();
};

// ---------- mottagare ----------
let dstList = [], dstCurrent = '';

function dstFill(d) {
  const f = $('dst-form').elements;
  dstCurrent = d?.name ?? '';
  const v = d ?? { name: '', protocol: 'sftp', host: '', port: 0, user: '', remote_dir: '', profile: '', key_file: '', ca_cert: '', parallel: 2, temp_upload: true, active_mode: false };
  for (const k of ['name', 'protocol', 'host', 'bucket', 'region', 'user', 'remote_dir', 'profile', 'key_file', 'ca_cert']) f[k].value = v[k] ?? '';
  f.port.value = v.port || '';
  f.parallel.value = v.parallel || 2;
  f.temp_upload.checked = v.temp_upload;
  f.active_mode.checked = v.active_mode;
  f.password.value = '';
  f.password.placeholder = d?.has_password ? 'sparat – lämna tomt för att behålla' : '';
  $('dst-remove').disabled = !d;
  $('dst-msg').textContent = '';
  f.client_key.value = '';
  f.client_secret.value = '';
  dstProtocol();
}

const CLOUD = {
  gdrive: { name: 'Google', hint: 'C:\\Users\\…\\Downloads\\client_secret_….json', todo: 'Ange klientfilen du laddade ner från Google Cloud Console.' },
  dropbox: { name: 'Dropbox', hint: 'från appens sida hos Dropbox', todo: 'Ange appnyckeln. Omdirigeringen http://localhost:53682/callback ska vara registrerad hos Dropbox.' },
  box: { name: 'Box', hint: 'från appens Configuration hos Box', todo: 'Ange klient-id och klienthemlighet. Omdirigeringen http://localhost:53682/callback ska vara registrerad hos Box.' },
  onedrive: { name: 'Microsoft', hint: 'från appregistreringen i Microsoft Entra', todo: 'Ange program-id (Application ID). Appen ska vara registrerad som mobil- och skrivbordsprogram med omdirigeringen http://localhost:53682/callback.' },
};

// Fälten och deras namn följer protokollet: S3 har bucket och nycklar, WebDAV en adress, FTP/SSH server och port.
const HOST_HINT = { s3: 'https://s3.eu-north-1.amazonaws.com', webdav: 'https://moln.exempel.se/remote.php/dav/files/anna' };
function dstProtocol() {
  const f = $('dst-form'), p = f.elements.protocol.value, i = { s3: 1, webdav: 2, gdrive: 3, dropbox: 4, box: 5, onedrive: 6 }[p] ?? 0;
  for (const el of f.querySelectorAll('[data-p]')) el.hidden = !el.dataset.p.split(' ').includes(p);
  for (const el of f.querySelectorAll('[data-t]')) el.textContent = el.dataset.t.split('|')[i];
  f.elements.host.placeholder = HOST_HINT[p] ?? 'ftp.exempel.se';
  const c = CLOUD[p];
  if (c) {
    const d = dstList.find((x) => x.name === dstCurrent);
    f.elements.client_key.placeholder = c.hint;
    $('dst-login').textContent = `Logga in hos ${c.name}…`;
    $('dst-login-state').textContent = d?.protocol === p && d.has_password ? 'Inloggad. Logga in igen bara om inloggningen har gått ut.' : `Inte inloggad än. ${c.todo}`;
  }
}
$('dst-form').elements.protocol.onchange = dstProtocol;

async function dstOpen(select) {
  try {
    const [ds, ps] = await Promise.all([invoke('destinations'), invoke('profiles')]);
    dstList = ds;
    $('dst-form').elements.profile.replaceChildren(new Option('Ingen', ''), ...ps.map((p) => new Option(p.name, p.name)));
  } catch (e) { fail(String(e)); return; }
  const pick = $('dst-pick');
  pick.replaceChildren(...dstList.map((d) => new Option(d.name, d.name)), new Option('Ny mottagare…', ''));
  pick.value = dstList.some((d) => d.name === select) ? select : dstList[0]?.name ?? '';
  dstFill(dstList.find((d) => d.name === pick.value));
  if (!$('dst').open) $('dst').showModal();
}

$('q-dests').onclick = () => dstOpen(dstCurrent);
$('dst-pick').onchange = () => dstFill(dstList.find((d) => d.name === $('dst-pick').value));

function dstForm() {
  const f = $('dst-form').elements;
  return {
    name: f.name.value.trim(), protocol: f.protocol.value, host: f.host.value.trim(), bucket: f.bucket.value.trim(), region: f.region.value.trim(), port: parseInt(f.port.value || '0', 10) || 0,
    user: f.user.value.trim(), remote_dir: f.remote_dir.value.trim(), temp_upload: f.temp_upload.checked, active_mode: f.active_mode.checked,
    key_file: f.key_file.value.trim(), ca_cert: f.ca_cert.value.trim(), profile: f.profile.value, parallel: Math.min(8, Math.max(1, parseInt(f.parallel.value || '2', 10) || 2)),
  };
}

$('dst-save').onclick = async () => {
  const f = $('dst-form').elements, d = dstForm();
  try {
    await invoke('save_destination', { d, password: f.password.value === '' ? null : f.password.value, oldName: dstCurrent });
  } catch (e) { $('dst-msg').textContent = String(e); return; }
  await dstOpen(d.name);
};

$('dst-login').onclick = async () => {
  const f = $('dst-form').elements, d = dstForm(), key = f.client_key.value.trim();
  if (!key) { $('dst-msg').textContent = CLOUD[d.protocol]?.todo ?? ''; return; }
  $('dst-login').disabled = true;
  $('dst-msg').textContent = '';
  $('dst-login-state').textContent = 'Logga in i webbläsaren som öppnades och kom sedan tillbaka hit…';
  try {
    await invoke('cloud_login', { d, key, clientSecret: f.client_secret.value, oldName: dstCurrent });
    await dstOpen(d.name);
  } catch (e) { $('dst-msg').textContent = String(e); dstProtocol(); }
  $('dst-login').disabled = false;
};

$('exp-dests').onclick = () => dstOpen(expTarget());
// När mottagarna ändrats medan exportdialogen är öppen: läs om listan och behåll valet om det finns kvar.
$('dst').addEventListener('close', async () => {
  if (!$('exp').open) return;
  try { expDests = await invoke('destinations'); } catch { return; }
  const t = $('exp-target'), keep = t.value;
  t.replaceChildren(new Option('Mapp på datorn', ''), ...expDests.map((d) => new Option(d.name, d.name)));
  t.value = expDests.some((d) => d.name === keep) ? keep : (dstCurrent && expDests.some((d) => d.name === dstCurrent) ? dstCurrent : '');
  expTargetChanged();
  expPreview();
});

$('dst-remove').onclick = async () => {
  if (!dstCurrent || !await confirm(`Ta bort mottagaren ${dstCurrent} och dess sparade lösenord? Historiken över sändningar behålls.`)) return;
  try { await invoke('remove_destination', { name: dstCurrent }); } catch (e) { $('dst-msg').textContent = String(e); return; }
  await dstOpen('');
};

// ---------- live från kameran (steg 10) ----------
const STAMP_FIELDS = [['creator', 'Fotograf'], ['rights', 'Upphovsrätt'], ['credit', 'Credit'], ['city', 'Stad'], ['country', 'Land'], ['caption', 'Bildtext']];
let liveRunning = false;
{
  const box = $('live-stamp');
  for (const [k, label] of STAMP_FIELDS) {
    const l = el('label', '', `${label} `);
    const i = el('input');
    Object.assign(i, { name: `stamp_${k}`, spellcheck: false });
    l.append(i);
    box.append(l);
  }
}

function liveConfig() {
  const f = $('live-form').elements;
  const stamp = {};
  for (const [k] of STAMP_FIELDS) if (f[`stamp_${k}`].value.trim()) stamp[k] = f[`stamp_${k}`].value.trim();
  return {
    port: parseInt(f.port.value || '2121', 10) || 2121,
    user: f.user.value.trim() || 'kamera',
    stamp,
    forward: {
      enabled: f.fw_enabled.checked, dest: f.fw_dest.value, profile: f.fw_profile.value, picks: f.fw_picks.checked,
      min_rating: +f.fw_min_rating.value, require_caption: f.fw_caption.checked, max_edge: 0, quality: 90,
    },
  };
}

function liveShowStatus(s) {
  liveRunning = s.running;
  $('live-toggle').textContent = s.running ? 'Stoppa' : 'Starta';
  $('live-open').setAttribute('aria-pressed', String(s.running));
  const b = $('live-stat');
  b.hidden = !s.running && !s.error;
  b.className = `link${s.error ? ' err' : ' live'}`;
  b.textContent = s.running ? `Live: ${s.imported} mottagna${s.forwarded ? ` · ${s.forwarded} vidaresända` : ''}${s.waiting ? ` · ${s.waiting} väntar på uppgifter` : ''}` : 'Live: fel';
  b.title = s.error ?? (s.last ? `Senast: ${s.last}` : '');
}

async function liveOpen() {
  if (!all.length) return toast('Öppna ett jobb först');
  let s, ds, ps;
  try { [s, ds, ps] = await Promise.all([invoke('live_settings'), invoke('destinations'), invoke('profiles')]); } catch (e) { fail(String(e)); return; }
  const f = $('live-form').elements, c = s.config;
  f.port.value = c.port;
  f.user.value = c.user;
  f.password.value = '';
  f.password.placeholder = s.has_password ? 'sparat – lämna tomt för att behålla' : 'krävs';
  for (const [k] of STAMP_FIELDS) f[`stamp_${k}`].value = c.stamp[k] ?? '';
  f.fw_dest.replaceChildren(...ds.map((d) => new Option(d.name, d.name)));
  f.fw_dest.value = c.forward.dest;
  f.fw_profile.replaceChildren(new Option('Mottagarens standard', ''), ...ps.map((p) => new Option(p.name, p.name)));
  f.fw_profile.value = c.forward.profile;
  f.fw_enabled.checked = c.forward.enabled && ds.length > 0;
  f.fw_enabled.disabled = ds.length === 0;
  f.fw_picks.checked = c.forward.picks;
  f.fw_min_rating.value = String(c.forward.min_rating);
  f.fw_caption.checked = c.forward.require_caption;
  $('live-info').textContent = `Ställ in kamerans FTP-överföring på server ${s.ips.join(' eller ') || '(ingen nätverksadress hittades)'}, port ${c.port}, passivt läge, användare ${c.user}. Passiva portar ${s.passive}. Windows kan fråga om brandväggen första gången.${ds.length ? '' : ' Lägg till en mottagare under Exportera → Mottagare för att kunna skicka vidare.'}`;
  $('live-msg').textContent = '';
  try { liveShowStatus(await invoke('live_status')); } catch { /* visas vid nästa uppdatering */ }
  $('live').showModal();
}

async function liveSave() {
  const f = $('live-form').elements;
  await invoke('save_live_settings', { config: liveConfig(), password: f.password.value || null });
  f.password.value = '';
}

$('live-open').onclick = (e) => { e.currentTarget.blur(); liveOpen(); };
$('live-stat').onclick = (e) => { e.currentTarget.blur(); liveOpen(); };
$('live-save').onclick = async () => {
  try { await liveSave(); $('live-msg').textContent = ''; } catch (e) { $('live-msg').textContent = String(e); }
};
$('live-toggle').onclick = async () => {
  try {
    if (liveRunning) {
      await invoke('live_stop');
    } else {
      await liveSave();
      liveShowStatus(await invoke('live_start'));
    }
    liveShowStatus(await invoke('live_status'));
    $('live-msg').textContent = '';
  } catch (e) { $('live-msg').textContent = String(e); }
};

setInterval(async () => {
  if (!all.length) return;
  try { liveShowStatus(await invoke('live_status')); } catch { /* inget jobb */ }
}, 2000);

// Nya bilder från kameran: läs om listan; markören står kvar på samma bild.
window.__TAURI__.event.listen('live-imported', async () => {
  try { all = await invoke('photos'); } catch { return; }
  applyFilter();
  sharpRefresh();
});

// ---------- skärpebedömning (steg 12) ----------
// Bedömningen körs i bakgrunden med lägsta prioritet. Varje färdig bild kommer som en händelse och uppdateras på
// plats; filtret räknas inte om (som vid märkning), så att ingen bild försvinner under markören.
let sharpOn = false, sharpLeft = 0;
function sharpShow() {
  const b = $('sharp');
  const flagged = all.filter((p) => p.sharp?.flagged).length;
  b.textContent = !sharpOn ? 'Skärpa: av' : `Skärpa: ${sharpLeft ? `${sharpLeft} kvar · ` : ''}${flagged} att granska`;
  b.classList.toggle('warn', sharpOn && flagged > 0);
  b.hidden = !sharpOn; // i statusraden bara när bedömningen körs; på och av finns i Verktyg
  $('sharp-filter').hidden = !sharpOn;
  $('sharp-menu').textContent = sharpOn ? 'Skärpebedömning: på' : 'Skärpebedömning: av';
}
async function sharpRefresh() {
  try { ({ enabled: sharpOn, left: sharpLeft } = await invoke('sharp_status')); } catch { return; }
  sharpShow();
}
$('sharp-menu').onclick = (e) => { e.currentTarget.closest('details').open = false; sharpToggle(); };
$('sharp').onclick = (e) => { e.currentTarget.blur(); sharpToggle(); };
async function sharpToggle() {
  if (!all.length) return toast('Öppna en mapp först.');
  const on = !sharpOn;
  if (on && !await confirm('Slå på skärpebedömning för jobbet? Bilderna bedöms i bakgrunden när inget annat behöver datorn. Bedömningen flaggar bara bilder att granska; den ändrar aldrig betyg, val eller avvisning.')) return;
  try { ({ enabled: sharpOn, left: sharpLeft } = await invoke('set_sharp', { on })); } catch (err) { fail(String(err)); }
  sharpShow();
}
window.__TAURI__.event.listen('sharp-result', (e) => {
  const [id, s, left] = e.payload;
  sharpLeft = left;
  const p = all.find((x) => x.id === id);
  if (!p) return;
  p.sharp = s;
  const i = view.findIndex((x) => x.id === id), el = cells.get(id);
  if (el && i >= 0) paint(el, p, i);
  if (view[cur]?.id === id && mode === 'loupe') show();
  sharpShow();
});

// ---------- mätning (R1) ----------
// Event Timing: webbläsarens egen tid från riktig tangent till nästa ritade bildruta (≥ 16 ms registreras).
const timings = [];
let keydowns = 0;
document.addEventListener('keydown', (e) => { if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') keydowns++; }, true);
try {
  new PerformanceObserver((list) => {
    for (const en of list.getEntries()) if (en.name === 'keydown') timings.push({ duration: en.duration, processing: en.processingEnd - en.processingStart, mode });
  }).observe({ type: 'event', durationThreshold: 16, buffered: true });
} catch { /* äldre WebKit saknar Event Timing */ }

/// Mätningar mot SPEC 7.1 utan riktiga tangenttryck: `--bench [grid] [loupe]` (se bench/perf.ps1). Mäter tiden till
/// första ritade miniatyren, rullning i rutnätet och bildbyte i storbild (två varv: tom cache, sedan samma bilder
/// igen), sparar rapporten i reports/ och avslutar. Bildbytet skickas som tangenthändelser i sidan, så OS:ets egen
/// tangentfördröjning ingår inte (den mäts med bench/keys.ps1).
async function runBench(args) {
  const frame = () => new Promise((r) => requestAnimationFrame(r));
  const pct = (v, p) => { const s = [...v].sort((a, b) => a - b); return Math.round(s[Math.min(s.length - 1, Math.round((s.length - 1) * p))] * 10) / 10; };
  const report = { kind: 'bench', when: new Date().toISOString(), photos: all.length, timeOrigin: performance.timeOrigin };
  for (let i = 0; i < 1800 && report.gridDrawnMs == null; i++) {
    const img = grid.querySelector('.cell img');
    if (img?.complete && img.naturalWidth) report.gridDrawnMs = Math.round(performance.now()); // från sidans start
    else await frame();
  }
  if (args.includes('grid')) {
    // Rullning i jämn takt (40 px per bildruta) i fyra sekunder; en bildruta räknas som tappad över 1,5 × 16,7 ms.
    const gaps = [];
    let last = await frame();
    const end = last + 4000;
    while (last < end && grid.scrollTop + grid.clientHeight < grid.scrollHeight) {
      grid.scrollTop += 40;
      const t = await frame();
      gaps.push(t - last);
      last = t;
    }
    report.scroll = { frames: gaps.length, dropped: gaps.filter((g) => g > 25).length, p95: pct(gaps, 0.95), max: Math.round(Math.max(...gaps)) };
    report.scroll.droppedPct = Math.round(report.scroll.dropped / gaps.length * 1000) / 10;
  }
  if (args.includes('loupe') && view.length > 1) {
    const shown = async (id) => {
      for (let i = 0; i < 600; i++) {
        const img = $('stage').querySelector(':scope > img');
        if (img?.src.includes(`/s/${id}?`) && img.complete && img.naturalWidth) { await frame(); return true; }
        await frame();
      }
      return false;
    };
    report.loupe = [];
    setMode('loupe');
    for (const pass of ['tom cache', 'samma bilder igen']) {
      cur = 0;
      show();
      await shown(view[0].id);
      const times = [];
      let missed = 0;
      const n = Math.min(240, view.length - 1);
      for (let k = 0; k < n; k++) {
        const id = view[cur + 1].id;
        const t0 = performance.now();
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
        if (await shown(id)) times.push(performance.now() - t0); else missed++;
        await new Promise((r) => setTimeout(r, 150)); // samma takt som bench/keys.ps1
      }
      report.loupe.push({ pass, n, missed, p50: pct(times, 0.5), p95: pct(times, 0.95), max: Math.round(Math.max(...times)) });
    }
  }
  console.log(report);
  await invoke('save_report', { json: JSON.stringify(report, null, 2) });
  await invoke('quit');
}

async function saveReport() {
  const d = timings.map((t) => t.duration).sort((a, b) => a - b);
  const n = Math.max(keydowns, d.length);
  const all8 = [...Array(Math.max(0, n - d.length)).fill(8), ...d];
  const q = (p) => all8[Math.min(all8.length - 1, Math.floor((p / 100) * all8.length))];
  const report = { when: new Date().toISOString(), job: $('dir').value, photos: all.length, mode, arrow_keys: keydowns, over_16ms: d.length,
    p50: q(50), p95: q(95), p99: q(99), max: d.at(-1) ?? 0, ua: navigator.userAgent, entries: timings };
  try { toast(`Rapport sparad: ${await invoke('save_report', { json: JSON.stringify(report, null, 2) })}`); } catch (e) { fail(e); }
}

(async () => {
  const args = await invoke('startup_args');
  // Huvudfönstret behöver visas före mappöppningen så att statusraden syns.
  const ready = () => invoke('app_ready').catch(() => {});
  const m = args.indexOf('--video-matrix');
  if (m >= 0 && args[m + 1]) { ready(); return runMatrix(args[m + 1]); }
  const requested = args.find((a) => !a.startsWith('--'));
  await ready();
  if (localStorage.getItem('panel') === '1') togglePanel();
  const d = requested || recentFolders[0];
  const opening = d ? openJob(d) : null;
  pollImportCards();
  setInterval(pollImportCards, 2000);
  await opening;
  if (args.includes('--loupe') && view.length) setMode('loupe');
  if (args.includes('--zoom') && view.length) { setMode('loupe'); toggleZoom(); } // för tester utan tangentbord
  if (args.includes('--bench')) return runBench(args);
  if (!args.some((a) => a.startsWith('--'))) { setTimeout(autoCheckUpdate, 4000); offerCrashReport(); }
  // För skärmbildstester (bench/shot.ps1 -Click): `--click id,wait:2000,id` trycker på knappar i appen själv,
  // så att inga riktiga mus- eller tangenttryck behövs.
  const c = args.indexOf('--click');
  if (c >= 0 && args[c + 1]) {
    for (const step of args[c + 1].split(',')) {
      await new Promise((r) => setTimeout(r, step.startsWith('wait:') ? +step.slice(5) : 1200));
      if (!step.startsWith('wait:')) $(step)?.click();
    }
  }
})();

// ---------- kodersättningar och vattenmärke (Inställningar) ----------
$('codes-load').onclick = async () => {
  const p = await window.__TAURI__.dialog.open({ title: 'Kodfil (t.ex. från Photo Mechanic)', filters: [{ name: 'Text', extensions: ['txt', 'tsv', 'csv'] }] });
  if (!p) return;
  try { $('codes-text').value = await invoke('codes_import', { path: p }); $('codes-status').textContent = 'Inläst; spara för att använda koderna.'; } catch (e) { fail(e); }
};
$('codes-save').onclick = async () => {
  try { $('codes-status').textContent = `${await invoke('codes_save', { text: $('codes-text').value })} koder sparade.`; } catch (e) { fail(e); }
};

let wmCurrent = null;
function wmShow(w) {
  wmCurrent = w;
  $('wm-file').textContent = w.image ? w.image.split(/[\\/]/).pop() : 'Ingen bild vald';
  $('wm-file').title = w.image;
  $('wm-pos').value = w.position;
  $('wm-size').value = w.size;
  $('wm-opacity').value = w.opacity;
}
async function wmSave(change) {
  const w = { ...wmCurrent, ...change };
  try { await invoke('watermark_save', { wm: w }); wmShow(w); } catch (e) { fail(e); wmShow(wmCurrent); }
}
$('wm-pick').onclick = async () => {
  const p = await window.__TAURI__.dialog.open({ title: 'Vattenmärke', filters: [{ name: 'PNG', extensions: ['png'] }] });
  if (p) wmSave({ image: p });
};
$('wm-pos').onchange = (e) => wmSave({ position: e.target.value });
const clampPct = (v, d) => Math.min(100, Math.max(1, parseInt(v, 10) || d));
$('wm-size').onchange = (e) => wmSave({ size: clampPct(e.target.value, 20) });
$('wm-opacity').onchange = (e) => wmSave({ opacity: clampPct(e.target.value, 70) });

// ---------- sök och ersätt ----------
function openReplace() {
  if (!view.length) return;
  const multi = sel.size > 1;
  $('replace').querySelector(`input[name=rep-scope][value=${multi ? 'sel' : 'view'}]`).checked = true;
  $('rep-status').textContent = '';
  $('replace').showModal();
  $('rep-find').focus();
}
$('rep-close').onclick = () => $('replace').close();
// Ersätt är formulärets knapp, så att Enter i sökfältet ersätter i stället för att stänga dialogen.
$('replace').querySelector('form').onsubmit = async (e) => {
  e.preventDefault();
  const scope = $('replace').querySelector('input[name=rep-scope]:checked').value;
  const ids = (scope === 'sel' ? view.filter((p) => sel.has(p.id)) : view).map((p) => p.id);
  try {
    const n = await invoke('replace_text', { ids, field: $('rep-field').value, find: $('rep-find').value, with: $('rep-with').value, ignoreCase: $('rep-case').checked });
    $('rep-status').textContent = n ? `Ändrat i ${n} ${n > 1 ? 'bilder' : 'bild'}.` : 'Ingen träff.';
    metaCache.clear();
    await refreshPhotos();
  } catch (e) { $('rep-status').textContent = String(e); }
};

// ---------- GPS från spårlogg ----------
let gpsFiles = [];
$('gps-open').onclick = () => {
  if (!view.length) return;
  $('gps').querySelector(`input[name=gps-scope][value=${sel.size > 1 ? 'sel' : 'view'}]`).checked = true;
  // Datorns tidszon vid den aktuella bildens tid är en bra gissning för kamerans.
  if ($('gps-tz').value === '') $('gps-tz').value = -new Date().getTimezoneOffset() / 60;
  $('gps-lang').value = localStorage.getItem('gpsLang') || 'en';
  $('gps-status').textContent = '';
  $('gps').showModal();
};
$('gps-close').onclick = () => $('gps').close();
$('gps-lang').onchange = (e) => localStorage.setItem('gpsLang', e.target.value);
$('gps-pick').onclick = async () => {
  const p = await window.__TAURI__.dialog.open({ title: 'Spårlogg', multiple: true, filters: [{ name: 'GPX', extensions: ['gpx'] }] });
  if (!p) return;
  gpsFiles = Array.isArray(p) ? p : [p];
  $('gps-files').textContent = gpsFiles.map((f) => f.split(/[\\/]/).pop()).join(', ');
};
$('gps').querySelector('form').onsubmit = async (e) => {
  e.preventDefault();
  if (!gpsFiles.length) { $('gps-status').textContent = 'Välj en GPX-fil först.'; return; }
  const scope = $('gps').querySelector('input[name=gps-scope]:checked').value;
  const ids = (scope === 'sel' ? view.filter((p) => sel.has(p.id)) : view).map((p) => p.id);
  const run = $('gps-run');
  run.disabled = true;
  try {
    const [tagged, outside] = await invoke('gps_tag', { ids, files: gpsFiles, tzOffsetS: Math.round(parseFloat($('gps-tz').value || '0') * 3600), maxGapS: Math.max(1, parseInt($('gps-gap').value, 10) || 10) * 60 });
    let msg = `${tagged} ${tagged === 1 ? 'bild' : 'bilder'} fick position${outside ? `, ${outside} låg utanför spåret (kontrollera tidszonen)` : ''}.`;
    $('gps-status').textContent = msg;
    if (tagged && $('gps-places').checked) {
      $('gps-status').textContent = `${msg} Hämtar ortnamn …`;
      const [filled, errors] = await invoke('gps_places', { ids, lang: $('gps-lang').value });
      msg += ` Ortnamn ifyllda på ${filled}.${errors.length ? ` Fel: ${errors[0]}` : ''}`;
    }
    $('gps-status').textContent = msg;
    metaCache.clear();
    await refreshPhotos();
  } catch (err) { $('gps-status').textContent = String(err); }
  run.disabled = false;
};


// ---------- språk ----------
{
  const sel = document.getElementById('lang-select');
  if (sel && window.__langs) {
    for (const [code, name] of window.__langs) sel.add(new Option(name, code, false, code === window.__lang));
    sel.addEventListener('change', () => window.setLang(sel.value));
  }
}
