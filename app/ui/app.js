// Fotourval, steg 3: granskning. Rutnät (virtualiserat), storbild (S), 100 % (F), märkning och filter.
const { invoke } = window.__TAURI__.core;
const BASE = navigator.userAgent.includes('Windows') ? 'http://fu.localhost' : 'fu://localhost';
const CELL = 200, AHEAD = 3, BEHIND = 1;
const COLORS = { 6: 'red', 7: 'yellow', 8: 'green', 9: 'blue' };
const RAW = /\.(cr2|cr3|crw|nef|nrw|arw|srf|sr2|raf|orf|rw2|pef|srw|dng|3fr|iiq|x3f|rwl)$/i;
const $ = (id) => document.getElementById(id);
const url = (lvl, id, p) => `${BASE}/${lvl}/${id}?p=${p}`;

let all = [];             // alla bilder i jobbet, i tidslinjens ordning
let view = [];            // de som passerar filtret
let cur = 0;              // index i view
let anchor = 0;           // start för Shift-markering
let sel = new Set();      // markerade id:n (rutnät)
let mode = 'grid';        // 'grid' | 'loupe'
let zoomed = false;
let dir = 1;              // senaste bläddringsriktning
let cols = 1;
const filt = { rating: 0, flag: 'all', color: 'all' };
const pre = new Map();    // id -> { ready, p: Promise<img> } för storbild
const cells = new Map();  // id -> rutnätscell

// ---------- hjälp ----------
function toast(msg) {
  const t = $('toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toast.timer); toast.timer = setTimeout(() => (t.hidden = true), 4000);
}

function status() {
  const p = view[cur];
  $('count').textContent = all.length ? `${view.length} av ${all.length} bilder${sel.size > 1 ? ` · ${sel.size} markerade` : ''}` : 'Inget jobb öppet';
  $('current').textContent = p ? `${p.name} · ${p.time}${p.estimated ? ' (uppskattad)' : ''} · ${p.camera} · ${'★'.repeat(p.rating) || '–'}${p.flag === 'pick' ? ' · vald' : p.flag === 'reject' ? ' · avvisad' : ''}` : '';
}

// ---------- filter ----------
function passes(p) {
  if (p.rating < filt.rating) return false;
  if (filt.flag === 'pick' && p.flag !== 'pick') return false;
  if (filt.flag === 'notreject' && p.flag === 'reject') return false;
  if (filt.flag === 'reject' && p.flag !== 'reject') return false;
  return filt.color === 'all' || p.color === filt.color;
}

// Filtret tillämpas när det ändras, inte när en bild märks: en bild man just avvisat ska inte försvinna under markören.
function applyFilter() {
  const keep = view[cur]?.id;
  view = all.filter(passes);
  const ids = new Set(view.map((p) => p.id));
  sel = new Set([...sel].filter((id) => ids.has(id)));
  const i = view.findIndex((p) => p.id === keep);
  cur = i >= 0 ? i : Math.min(cur, Math.max(0, view.length - 1));
  for (const el of cells.values()) el.remove();
  cells.clear();
  layout();
  if (mode === 'loupe') show();
  status();
}

// ---------- rutnät ----------
const grid = $('grid'), spacer = $('spacer');

let cellW = CELL;
function layout() {
  cols = Math.max(1, Math.floor(grid.clientWidth / CELL));
  cellW = Math.floor(grid.clientWidth / cols); // cellerna fyller bredden i stället för att lämna en remsa
  spacer.style.height = `${Math.ceil(view.length / cols) * CELL}px`;
  renderGrid();
}

function paint(el, p, i) {
  el.classList.toggle('cur', i === cur);
  el.classList.toggle('sel', sel.has(p.id));
  el.classList.toggle('reject', p.flag === 'reject');
  const b = el.lastChild;
  b.className = `badge ${p.color}`;
  b.textContent = `${'★'.repeat(p.rating)}${p.flag === 'pick' ? ' ⚑' : ''}`;
}

function renderGrid() {
  if (mode !== 'grid') return;
  const r0 = Math.max(0, Math.floor(grid.scrollTop / CELL) - 2);
  const r1 = Math.ceil((grid.scrollTop + grid.clientHeight) / CELL) + 2;
  const want = new Set();
  for (let i = r0 * cols; i < Math.min(view.length, r1 * cols); i++) {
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
      el.append(img, document.createElement('div'));
      spacer.append(el);
      cells.set(p.id, el);
    }
    el.dataset.i = i;
    el.style.width = `${cellW}px`;
    el.style.transform = `translate(${(i % cols) * cellW}px, ${Math.floor(i / cols) * CELL}px)`;
    paint(el, p, i);
  }
  for (const [id, el] of cells) if (!want.has(id)) { el.remove(); cells.delete(id); }
}

function ensureVisible() {
  const top = Math.floor(cur / cols) * CELL;
  if (top < grid.scrollTop) grid.scrollTop = top;
  else if (top + CELL > grid.scrollTop + grid.clientHeight) grid.scrollTop = top + CELL - grid.clientHeight;
}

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
  if (e.ctrlKey || e.metaKey) { sel.has(id) ? sel.delete(id) : sel.add(id); anchor = i; }
  else if (e.shiftKey) selectRange(anchor, i);
  else { sel = new Set([id]); anchor = i; }
  cur = i;
  renderGrid(); status();
});
grid.addEventListener('dblclick', (e) => { if (e.target.closest('.cell')) setMode('loupe'); });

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
  const p = view[cur];
  if (!p) { $('stage').replaceChildren(); $('badge').textContent = ''; return; }
  const near = [];
  for (let k = 1; k <= AHEAD; k++) if (view[cur + dir * k]) near.push(view[cur + dir * k]);
  for (let k = 1; k <= BEHIND; k++) if (view[cur - dir * k]) near.push(view[cur - dir * k]);
  invoke('focus', { current: p.id, neighbors: near.map((n) => n.id) });
  const e = load(p.id, 0);
  near.forEach((n) => load(n.id, 1));
  const keep = new Set([p.id, ...near.map((n) => n.id)]);
  for (const id of pre.keys()) if (!keep.has(id)) pre.delete(id);
  let img;
  try { img = await e.p; } catch {
    if (view[cur]?.id === p.id && mode === 'loupe' && !zoomed) { $('stage').replaceChildren(); $('badge').textContent = 'Ingen förhandsvisning för den här filen'; }
    return;
  }
  if (view[cur]?.id !== p.id || mode !== 'loupe' || zoomed) return;
  $('stage').replaceChildren(img);
  $('badge').textContent = '';
}

async function toggleZoom() {
  const p = view[cur];
  if (mode !== 'loupe' || !p) return;
  zoomed = !zoomed;
  if (!zoomed) { show(); return; }
  $('badge').textContent = 'Laddar full upplösning…';
  const img = new Image();
  img.src = url('f', p.id, 0);
  try { await img.decode(); } catch { if (zoomed) $('badge').textContent = 'Ingen förhandsvisning i full upplösning'; return; }
  if (!zoomed || view[cur]?.id !== p.id) return;
  img.style.width = `${img.naturalWidth / devicePixelRatio}px`; // 100 % = en bildpunkt per skärmpunkt
  const box = document.createElement('div');
  box.className = 'zoom';
  box.append(img);
  $('stage').replaceChildren(box);
  box.scrollLeft = (box.scrollWidth - box.clientWidth) / 2;
  box.scrollTop = (box.scrollHeight - box.clientHeight) / 2;
  // shortcut: RAW-avkodning (L2) saknas än; märket visar ärligt att 100 % är kamerans inbäddade bild.
  $('badge').textContent = `100 % · ${RAW.test(p.name) ? 'Kamerans inbäddade JPEG' : 'Originalfil'} ${img.naturalWidth}×${img.naturalHeight}`;
}

function setMode(m) {
  mode = m;
  zoomed = false;
  $('grid').hidden = m !== 'grid';
  $('loupe').hidden = m !== 'loupe';
  if (m === 'grid') { pre.clear(); layout(); ensureVisible(); renderGrid(); grid.focus(); }
  else show();
  status();
}

// ---------- navigering och märkning ----------
function move(d, extend) {
  const n = Math.max(0, Math.min(view.length - 1, cur + d));
  if (n === cur || !view.length) return;
  dir = Math.sign(d);
  cur = n;
  if (mode === 'grid') {
    if (extend) selectRange(anchor, cur);
    else { sel = new Set([view[cur].id]); anchor = cur; }
    ensureVisible();
    renderGrid();
  } else {
    zoomed = false;
    show();
  }
  status();
}

async function mark(change) {
  const targets = mode === 'grid' && sel.size > 1 ? view.filter((p) => sel.has(p.id)) : [view[cur]].filter(Boolean);
  if (!targets.length) return;
  if ('color' in change && targets.every((p) => p.color === change.color)) change.color = ''; // samma färg igen tar bort den
  const before = targets.map((p) => ({ ...p }));
  for (const p of targets) Object.assign(p, change);
  renderGrid(); status();
  try {
    await invoke('set_marks', { ids: targets.map((p) => p.id), rating: change.rating ?? null, color: change.color ?? null, flag: change.flag ?? null });
  } catch (e) {
    targets.forEach((p, k) => Object.assign(p, before[k]));
    renderGrid(); status();
    toast(`Märkningen sparades inte: ${e}`);
  }
}

document.addEventListener('keydown', (e) => {
  const tag = e.target.tagName;
  if (tag === 'INPUT' || tag === 'SELECT') {
    if (e.key === 'Enter' && e.target.id === 'dir') openJob(e.target.value);
    if (e.key === 'Escape') e.target.blur();
    return;
  }
  const k = e.key;
  if (k === 'ArrowRight') move(1, e.shiftKey);
  else if (k === 'ArrowLeft') move(-1, e.shiftKey);
  else if (k === 'ArrowDown' && mode === 'grid') move(cols, e.shiftKey);
  else if (k === 'ArrowUp' && mode === 'grid') move(-cols, e.shiftKey);
  else if (k === 'Enter' && mode === 'grid' && view.length) setMode('loupe');
  else if (k === 'Escape') zoomed ? toggleZoom() : mode === 'loupe' && setMode('grid');
  else if (k === 'g' || k === 'G') setMode('grid');
  else if (/^[0-5]$/.test(k)) mark({ rating: +k });
  else if (COLORS[k]) mark({ color: COLORS[k] });
  else if (k === 'p' || k === 'P') mark({ flag: 'pick' });
  else if (k === 'x' || k === 'X') mark({ flag: 'reject' });
  else if (k === 'u' || k === 'U') mark({ flag: '' });
  else if (k === 'z' || k === 'Z') toggleZoom();
  else if ((k === 'a' || k === 'A') && (e.ctrlKey || e.metaKey) && mode === 'grid') { sel = new Set(view.map((p) => p.id)); renderGrid(); status(); }
  else if (k === 'F9') saveReport();
  else return;
  e.preventDefault();
});

// ---------- jobb ----------
async function openJob(d) {
  try { all = await invoke('open_job', { dir: d }); } catch (e) { toast(e); return; }
  $('dir').value = d;
  pre.clear();
  sel = new Set();
  cur = 0; anchor = 0;
  view = [];
  applyFilter();
  if (view.length) sel = new Set([view[0].id]);
  renderGrid(); status();
  grid.focus();
}

$('open').onclick = () => openJob($('dir').value);
for (const [id, key] of [['f-rating', 'rating'], ['f-flag', 'flag'], ['f-color', 'color']]) {
  $(id).onchange = (e) => { filt[key] = key === 'rating' ? +e.target.value : e.target.value; e.target.blur(); applyFilter(); };
}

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

async function saveReport() {
  const d = timings.map((t) => t.duration).sort((a, b) => a - b);
  const n = Math.max(keydowns, d.length);
  const all8 = [...Array(Math.max(0, n - d.length)).fill(8), ...d];
  const q = (p) => all8[Math.min(all8.length - 1, Math.floor((p / 100) * all8.length))];
  const report = { when: new Date().toISOString(), job: $('dir').value, photos: all.length, mode, arrow_keys: keydowns, over_16ms: d.length,
    p50: q(50), p95: q(95), p99: q(99), max: d.at(-1) ?? 0, ua: navigator.userAgent, entries: timings };
  try { toast(`Rapport sparad: ${await invoke('save_report', { json: JSON.stringify(report, null, 2) })}`); } catch (e) { toast(e); }
}

(async () => {
  const args = await invoke('startup_args');
  const d = args.find((a) => !a.startsWith('--'));
  if (!d) return;
  await openJob(d);
  if (args.includes('--loupe') && view.length) setMode('loupe');
})();
