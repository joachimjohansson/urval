// Urval, steg 3: granskning. Rutnät (virtualiserat), storbild (S), 100 % (F), märkning och filter.
const { invoke } = window.__TAURI__.core;
const BASE = navigator.userAgent.includes('Windows') ? 'http://fu.localhost' : 'fu://localhost';
const CELL = 200, AHEAD = 3, BEHIND = 1;
const COLORS = { 6: 'red', 7: 'yellow', 8: 'green', 9: 'blue' };
const RAW = /\.(cr2|cr3|crw|nef|nrw|arw|srf|sr2|raf|orf|rw2|pef|srw|dng|3fr|iiq|x3f|rwl|ori)$/i;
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
// Mängderna i filtret: tom = alla. Flera val i samma grupp = något av dem.
const filt = { flag: new Set(), rating: 0, ratingOp: 'ge', color: new Set(), kind: new Set(), sharp: new Set(), text: '', sort: 'time' };
const pre = new Map();    // id -> { ready, p: Promise<img> } för storbild
const cells = new Map();  // id -> rutnätscell

// ---------- hjälp ----------
function toast(msg) {
  const t = $('toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toast.timer); toast.timer = setTimeout(() => (t.hidden = true), 4000);
}

// Fel som annars bara skulle synas i konsolen (t.ex. i en async-knapp) visas för användaren.
window.addEventListener('error', (e) => toast(`Fel i gränssnittet: ${e.message} (rad ${e.lineno})`));
window.addEventListener('unhandledrejection', (e) => toast(`Fel i gränssnittet: ${e.reason?.message ?? e.reason}`));

function status() {
  const p = view[cur];
  $('count').textContent = all.length ? `${view.length} av ${all.length} bilder${sel.size > 1 ? ` · ${sel.size} markerade` : ''}` : 'Inget jobb öppet';
  $('current').textContent = p
    ? [p.pair?.length ? `${p.name} + ${p.pair.map((n) => n.slice(n.lastIndexOf('.') + 1).toUpperCase()).join(' + ')}` : p.name, `${p.time}${p.estimated ? ' (uppskattad)' : ''}`, p.camera, '★'.repeat(p.rating) || '–', p.flag === 'pick' ? 'vald' : p.flag === 'reject' ? 'avvisad' : ''].filter(Boolean).join(' · ')
    : '';
  $('mark-pick').setAttribute('aria-pressed', String(p?.flag === 'pick'));
  $('mark-reject').setAttribute('aria-pressed', String(p?.flag === 'reject'));
  $('empty').hidden = view.length > 0 || !all.length;
  schedulePanel();
}

// ---------- filter ----------
function passes(p) {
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
  b.textContent = [isVideo(p) && `▶ ${fmtDur(p.duration_ms)}`, '★'.repeat(p.rating), p.flag === 'pick' && '⚑', p.conflicts?.length && '⚠ konflikt', p.sharp?.flagged && 'oskarp?'].filter(Boolean).join(' ');
  b.title = p.sharp?.flagged ? `Skärpa att granska (${p.sharp.confidence} säkerhet): ${p.sharp.note}` : '';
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
  $('sharp-region').hidden = true;
  if (!p) { $('stage').replaceChildren(); $('badge').textContent = ''; return; }
  const near = [];
  for (let k = 1; k <= AHEAD; k++) if (view[cur + dir * k]) near.push(view[cur + dir * k]);
  for (let k = 1; k <= BEHIND; k++) if (view[cur - dir * k]) near.push(view[cur - dir * k]);
  invoke('focus', { current: p.id, neighbors: near.map((n) => n.id) });
  const e = load(p.id, 0);
  near.forEach((n) => load(n.id, 1));
  const keep = new Set([p.id, ...near.map((n) => n.id)]);
  for (const id of pre.keys()) if (!keep.has(id)) pre.delete(id);
  if (isVideo(p)) return showVideo(p);
  let img;
  try { img = await e.p; } catch {
    if (view[cur]?.id === p.id && mode === 'loupe' && !zoomed) { $('stage').replaceChildren(); $('badge').textContent = 'Ingen förhandsvisning för den här filen'; }
    return;
  }
  if (view[cur]?.id !== p.id || mode !== 'loupe' || zoomed) return;
  $('stage').replaceChildren(img);
  $('badge').textContent = p.sharp?.flagged ? `Skärpa att granska (${p.sharp.confidence} säkerhet): ${p.sharp.note}. Streckad ruta = skarpaste regionen.` : '';
  showRegion();
}

/// Den skarpaste regionen i en flaggad bild, som en streckad ruta över bilden i storbild.
function showRegion() {
  const box = $('sharp-region'), p = view[cur], img = $('stage').querySelector(':scope > img');
  if (!p?.sharp?.flagged || !img || mode !== 'loupe' || zoomed) { box.hidden = true; return; }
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
  $('grid').hidden = true;
  $('loupe').hidden = false;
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
  if (mode !== 'loupe' || !p || isVideo(p)) return;
  zoomed = !zoomed;
  showRegion();
  if (!zoomed) { show(); return; }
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

async function zoomIn(rel) {
  const p = view[cur];
  $('badge').textContent = RAW.test(p.name) ? 'Laddar full upplösning (RAW-avkodning kan ta några sekunder)…' : 'Laddar full upplösning…';
  const img = new Image();
  let fromRaw = false, preview = false;
  try {
    const full = fetch(url('f', p.id, 0)).then((r) => r.blob());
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
    const blob = await full;
    // Kärnan märker RAW-avkodade bilder (L2) med en JPEG-kommentar i början; se RAW_MARK i core/src/preview.rs.
    fromRaw = new TextDecoder('latin1').decode(await blob.slice(0, 32).arrayBuffer()).includes('Urval L2 RAW');
    img.src = URL.createObjectURL(blob);
    try { await img.decode(); } finally { URL.revokeObjectURL(img.src); } // bilden är avkodad; blobben behövs inte mer
  } catch { if (zoomed) $('badge').textContent = 'Ingen förhandsvisning i full upplösning'; return; }
  if (!zoomed || view[cur]?.id !== p.id) return;
  // Har man dragit i förhandsvisningen under tiden behålls det stället.
  zoomBox(img, img.naturalWidth / devicePixelRatio, preview ? zoomCenter() : rel); // 100 % = en bildpunkt per skärmpunkt
  $('badge').textContent = `100 % · ${fromRaw ? `RAW-avkodad, ${$('camera-look').checked ? 'kamerans färger' : 'neutrala färger'}` : RAW.test(p.name) ? 'Kamerans inbäddade JPEG' : p.pair?.length ? 'Kamerans JPEG' : 'Originalfil'} ${img.naturalWidth}×${img.naturalHeight}`;
}

function setMode(m) {
  mode = m;
  zoomed = false;
  $('grid').hidden = m !== 'grid';
  $('loupe').hidden = m !== 'loupe';
  $('to-grid').hidden = m !== 'loupe';
  showRegion();
  if (m === 'grid') { pre.clear(); layout(); ensureVisible(); renderGrid(); grid.focus(); }
  else show();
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
  } else {
    // Inzoomat stannar inzoomat på samma ställe i nästa bild (utom video).
    const rel = zoomCenter(), keep = zoomed && !isVideo(view[cur]);
    zoomed = keep;
    show();
    if (keep) zoomIn(rel);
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
  if (document.querySelector('dialog[open]')) return; // dialogen sköter sina egna tangenter, Esc stänger den
  if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') {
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
  else if (k === ' ' && mode === 'loupe' && $('stage').querySelector('video')) { const v = $('stage').querySelector('video'); v.paused ? v.play() : v.pause(); }
  else if ((k === 'a' || k === 'A') && (e.ctrlKey || e.metaKey) && mode === 'grid') { sel = new Set(view.map((p) => p.id)); renderGrid(); status(); }
  else if (k === 'i' || k === 'I') togglePanel();
  else if ((k === 'f' || k === 'F') && (e.ctrlKey || e.metaKey)) $('search').focus();
  else if (k === 'F2') $('ren-open').click();
  else if ((k === 'e' || k === 'E') && (e.ctrlKey || e.metaKey)) $('exp-open').click();
  else if (k === 'F9') saveReport();
  else return;
  e.preventDefault();
});

// ---------- jobb ----------
async function openJob(d) {
  try { all = await invoke('open_job', { dir: d }); } catch (e) { toast(e); return; }
  invoke('cloud_only').then((n) => n && toast(`${n} fil${n > 1 ? 'er' : ''} i mappen finns bara i molnet och visas inte. Välj "Behåll alltid på den här enheten" i OneDrive och öppna mappen igen.`)).catch(() => {});
  $('dir').value = d;
  pre.clear();
  metaCache.clear();
  lastPulled = 0;
  lastConflicts = 0;
  sel = new Set();
  cur = 0; anchor = 0;
  view = [];
  applyFilter();
  if (view.length) sel = new Set([view[0].id]);
  renderGrid(); status();
  grid.focus();
  sharpRefresh();
}

$('open').onclick = () => openJob($('dir').value);
$('to-grid').onclick = () => setMode('grid');
$('loupe').addEventListener('dblclick', () => setMode('grid'));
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
$('camera-look').checked = localStorage.getItem('cameraLook') !== 'off';
invoke('set_camera_look', { on: $('camera-look').checked });
$('camera-look').onchange = async (e) => {
  e.target.blur();
  localStorage.setItem('cameraLook', e.target.checked ? 'on' : 'off');
  await invoke('set_camera_look', { on: e.target.checked });
  if (zoomed) zoomIn(zoomCenter());
};

// ---------- filterraden ----------
function filterActive() {
  return !!(filt.flag.size || filt.rating || filt.color.size || filt.kind.size || filt.sharp.size || filt.text);
}
function paintFilterbar() {
  for (const b of document.querySelectorAll('#filterbar [data-f]')) b.setAttribute('aria-pressed', String(filt[b.dataset.f].has(b.dataset.v)));
  for (const b of document.querySelectorAll('#filterbar .star')) b.classList.toggle('on', +b.dataset.star <= filt.rating);
  $('f-rating-op').value = filt.ratingOp;
  $('filter-off').disabled = !filterActive();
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
// Filter av tar bort alla filter och sökningen men behåller sorteringen.
function resetFilters() {
  changeFilter(() => {
    for (const k of ['flag', 'color', 'kind', 'sharp']) filt[k].clear();
    filt.rating = 0; filt.ratingOp = 'ge'; filt.text = ''; $('search').value = '';
  });
}
$('filter-off').onclick = (e) => { e.currentTarget.blur(); resetFilters(); };
$('empty-reset').onclick = resetFilters;
$('browse').onclick = async (e) => {
  e.currentTarget.blur();
  const d = await window.__TAURI__.dialog.open({ directory: true, title: 'Välj mapp med bilder', defaultPath: $('dir').value.trim() || undefined });
  if (d) openJob(d);
};
// Knapparna växlar: samma flagga igen tar bort den (tangenterna P/X sätter, U tar bort).
for (const [id, flag] of [['mark-pick', 'pick'], ['mark-reject', 'reject']]) {
  $(id).onclick = (e) => { e.currentTarget.blur(); mark({ flag: view[cur]?.flag === flag ? '' : flag }); };
}

// ---------- metadata, XMP och kameror (steg 4) ----------
const FIELD_NAMES = { rating: 'Betyg', label: 'Färgetikett', caption: 'Bildtext', keywords: 'Nyckelord', creator: 'Kreatör', rights: 'Upphovsrätt' };
const TEXT_FIELDS = ['caption', 'keywords', 'creator', 'rights'];
// Nyhetsfälten kommer från kärnans register (fields.rs), så att panelen alltid har samma fält som XMP och exporten.
invoke('text_fields').then((fs) => {
  const box = $('news-fields');
  for (const f of fs.filter((f) => f.news)) {
    const lab = el('label', '', f.label + ' ');
    const inp = el('input');
    Object.assign(inp, { name: f.key, spellcheck: false, placeholder: f.list ? 'flera skiljs med komma' : '' });
    lab.append(inp);
    box.append(lab);
    TEXT_FIELDS.push(f.key);
    FIELD_NAMES[f.key] = f.label;
  }
  $('news-vars').textContent = fs.map((f) => `{${f.var}}`).join(' ');
}).catch((e) => toast(`Nyhetsfälten kunde inte läsas: ${e}`));
const metaCache = new Map(); // id -> [[tagg, värde], ...]
let panelOpen = false, panelTimer = 0, lastPulled = 0, lastConflicts = 0;

const targets = () => (mode === 'grid' && sel.size > 1 ? view.filter((p) => sel.has(p.id)) : [view[cur]].filter(Boolean));

function togglePanel() {
  panelOpen = !panelOpen;
  $('panel').hidden = !panelOpen;
  $('panel-toggle').setAttribute('aria-pressed', String(panelOpen));
  layout();
  schedulePanel();
}
$('panel-toggle').onclick = (e) => { togglePanel(); e.currentTarget.blur(); };

function schedulePanel() {
  if (!panelOpen) return;
  clearTimeout(panelTimer);
  panelTimer = setTimeout(renderPanel, 120); // vänta tills bläddrandet stannar innan ExifTool frågas
}

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

async function renderPanel() {
  const t = targets(), p = view[cur];
  if (!p) { $('panel-title').textContent = 'Ingen bild'; $('meta').replaceChildren(); return; }
  $('panel-title').textContent = t.length > 1 ? `${t.length} markerade bilder` : p.name;
  const form = $('edit');
  if (!form.contains(document.activeElement)) { // skriv inte över fält som användaren redigerar
    for (const f of TEXT_FIELDS) {
      const vals = new Set(t.map((x) => x[f]));
      const inp = form.elements[f];
      inp.dataset.ph ??= inp.placeholder;
      inp.value = vals.size === 1 ? [...vals][0] : '';
      inp.placeholder = vals.size > 1 ? 'Olika värden, lämna tomt för att behålla' : inp.dataset.ph;
    }
    $('edit-scope').textContent = t.length > 1 ? `Gäller ${t.length} bilder` : '';
  }
  const box = $('conflicts');
  box.replaceChildren();
  if (p.conflicts?.length) {
    let list = [];
    try { list = (await invoke('conflicts')).filter((c) => c.id === p.id); } catch { /* visas igen vid nästa uppdatering */ }
    for (const c of list) {
      const d = el('div', 'conflict');
      const keep = el('button', '', 'Behåll Urvals'), take = el('button', '', 'Ta filens');
      keep.onclick = () => resolveConflict(c, false);
      take.onclick = () => resolveConflict(c, true);
      const row = el('div', 'row');
      row.append(keep, take);
      d.append(el('b', '', `Konflikt: ${FIELD_NAMES[c.field] ?? c.field}`), el('span', '', `Urval: ${c.ours || '(tomt)'}`), el('span', '', `XMP-filen: ${c.theirs || '(tomt)'}`), row);
      box.append(d);
    }
  }
  let m = metaCache.get(p.id);
  if (!m) {
    $('meta').textContent = 'Läser metadata…';
    try { m = await invoke('metadata', { id: p.id }); metaCache.set(p.id, m); } catch (e) { $('meta').textContent = `Kunde inte läsa metadata: ${e}`; return; }
  }
  if (view[cur]?.id === p.id) renderMeta(m);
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
$('meta-filter').oninput = () => { const m = view[cur] && metaCache.get(view[cur].id); if (m) renderMeta(m); };

async function resolveConflict(c, keepTheirs) {
  try { await invoke('resolve', { id: c.id, field: c.field, keepTheirs }); } catch (e) { toast(`Konflikten löstes inte: ${e}`); return; }
  await refreshPhotos();
}

$('edit').onsubmit = async (e) => {
  e.preventDefault();
  const t = targets(), form = e.currentTarget;
  if (!t.length) return;
  try {
    for (const f of TEXT_FIELDS) {
      const v = form.elements[f].value, vals = new Set(t.map((x) => x[f]));
      if ((vals.size > 1 && v === '') || (vals.size === 1 && [...vals][0] === v)) continue; // oförändrat
      await invoke('set_text', { ids: t.map((x) => x.id), field: f, value: v });
    }
  } catch (err) { toast(`Sparades inte: ${err}`); return; }
  document.activeElement?.blur();
  await refreshPhotos();
  $('edit-scope').textContent = t.length > 1 ? `Sparat för ${t.length} bilder` : 'Sparat';
};

/// Läser om märkning och text från katalogen (efter XMP-synk eller textändring) utan att ändra ordning eller markör.
async function refreshPhotos() {
  let fresh;
  try { fresh = await invoke('photos'); } catch { return; }
  const byId = new Map(fresh.map((p) => [p.id, p]));
  for (const p of all) Object.assign(p, byId.get(p.id) ?? {});
  renderGrid();
  status();
}

setInterval(async () => {
  if (!all.length) return;
  let s;
  try { s = await invoke('xmp_status'); } catch { return; }
  const b = $('xmp');
  b.className = `link${s.error ? ' err' : s.conflicts ? ' warn' : ''}`;
  b.textContent = s.error ? 'XMP: fel' : s.conflicts ? `XMP: ${s.conflicts} konflikt${s.conflicts > 1 ? 'er' : ''}` : s.pending ? `XMP: ${s.pending} väntar` : 'XMP: sparat';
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
  if (e.currentTarget.title) return toast(e.currentTarget.title);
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
  try { list = await invoke('cameras'); } catch (err) { toast(err); return; }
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
      try { latest = await invoke('set_offset', { camera: +inp.dataset.id, ms }); } catch (err) { toast(`Korrigeringen sparades inte: ${err}`); }
    }
  }
  if (latest) { all = latest; applyFilter(); } // ny ordning; markören står kvar på samma bild
});

// ---------- namnbyte (steg 5) ----------
let renTimer = 0, renOk = false;
const renArgs = () => ({ template: $('ren-template').value, start: Math.max(0, parseInt($('ren-start').value || '1', 10) || 0) });

async function renPreview() {
  let p;
  try { p = await invoke('rename_preview', renArgs()); } catch (e) { $('ren-summary').textContent = String(e); return; }
  $('ren-interrupted').hidden = !p.interrupted;
  $('ren-undo').disabled = !p.can_undo || p.interrupted;
  renOk = p.problems.length === 0 && p.total > 0 && !p.interrupted;
  $('ren-run').disabled = !renOk;
  $('ren-summary').textContent = `${p.assets} bilder, ${p.total} filer får nytt namn${p.unchanged ? `, ${p.unchanged} heter redan så` : ''}${p.total > p.moves.length ? ` (visar de första ${p.moves.length})` : ''}.`;
  $('ren-problems').replaceChildren(...p.problems.slice(0, 20).map((x) => el('li', '', x)));
  $('ren-list').replaceChildren(...p.moves.map(([from, to, sidecar]) => {
    const row = el('div', sidecar ? 'sidecar' : '');
    row.append(el('span', '', from), el('span', '', '→'), el('span', '', to));
    return row;
  }));
}

for (const id of ['ren-template', 'ren-start']) {
  $(id).addEventListener('input', () => { clearTimeout(renTimer); renTimer = setTimeout(renPreview, 200); });
}

$('ren-open').onclick = (e) => {
  e.currentTarget.blur();
  if (!all.length) return toast('Öppna ett jobb först');
  $('ren').showModal();
  renPreview();
};

async function renApply(action) {
  for (const b of $('ren').querySelectorAll('button')) b.disabled = true;
  $('ren-summary').textContent = action === 'run' ? 'Byter namn…' : 'Arbetar…';
  try {
    const keep = view[cur]?.id;
    all = await invoke('rename_apply', { action, ...renArgs() });
    pre.clear();
    metaCache.clear();
    applyFilter();
    const i = view.findIndex((p) => p.id === keep);
    if (i >= 0) { cur = i; status(); }
    toast(action === 'run' ? 'Namnbytet är klart' : action === 'undo' ? 'Namnbytet är ångrat' : action === 'resume' ? 'Det avbrutna namnbytet är slutfört' : 'Det avbrutna namnbytet är tillbakarullat');
  } catch (err) {
    toast(`Namnbytet: ${err}`);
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
let expTimer = 0, expOk = false, expBusy = false;
const expIds = () => ($('exp-sel').checked ? view.filter((p) => sel.has(p.id)) : view).map((p) => p.id);
const expArgs = () => ({
  ids: expIds(),
  dest: $('exp-dest').value,
  original: $('exp-mode').value === 'original',
  size: +$('exp-size').value,
  quality: Math.min(100, Math.max(1, parseInt($('exp-quality').value || '90', 10) || 90)),
  profile: $('exp-profile').value,
  correction: $('exp-correct').value,
});
let expProfiles = [], expDests = [];
// Tom = export till en mapp; annars namnet på en mottagare (uppladdning via kön).
const expTarget = () => $('exp-target').value;
const sendArgs = () => ({ ...expArgs(), destination: expTarget(), resend: $('exp-resend').checked });

function expTargetChanged() {
  const t = expTarget(), d = expDests.find((x) => x.name === t);
  $('exp-dest-row').hidden = !!t;
  $('exp-resend-row').hidden = !t;
  $('exp-title').textContent = t ? `Skicka till ${t}` : 'Exportera';
  $('exp-run').textContent = t ? 'Skicka' : 'Exportera';
  if (d?.profile && expProfiles.some((p) => p.name === d.profile)) {
    $('exp-profile').value = d.profile;
    $('exp-profile').dispatchEvent(new Event('change'));
  }
}
$('exp-target').addEventListener('change', expTargetChanged);

async function expPreview() {
  $('exp-size').disabled = $('exp-quality').disabled = $('exp-mode').value === 'original';
  let p;
  try { p = await (expTarget() ? invoke('send_preview', sendArgs()) : invoke('export_preview', expArgs())); } catch (e) { $('exp-summary').textContent = String(e); expOk = false; $('exp-run').disabled = true; return; }
  const errors = p.issues.filter((i) => i.error).length, warns = p.issues.length - errors;
  expOk = p.problems.length === 0 && errors === 0 && p.files > 0;
  $('exp-run').disabled = !expOk || expBusy;
  const check = $('exp-profile').value ? ` Kontroll mot mottagaren: ${errors ? `${errors} fel` : 'inga fel'}${warns ? `, ${warns} varningar` : ''}.` : '';
  const skipped = p.skipped ? ` ${p.skipped} är redan skickade dit och hoppas över.` : '';
  $('exp-summary').textContent = p.files ? `${p.photos} bilder, ${p.files} filer.${check}${skipped}` : skipped.trim();
  const items = [
    ...p.problems.map((x) => el('li', '', x)),
    ...p.issues.filter((i) => i.error).map((i) => el('li', '', `${i.file}: ${i.message}`)),
    ...p.issues.filter((i) => !i.error).map((i) => el('li', 'warn', `${i.file}: ${i.message}`)),
  ];
  $('exp-problems').replaceChildren(...items.slice(0, 30));
}

// En profil sätter format, storlek och kvalitet; de kan ändras efteråt.
$('exp-profile').addEventListener('change', () => {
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

for (const id of ['exp-dest', 'exp-mode', 'exp-size', 'exp-quality', 'exp-sel', 'exp-view', 'exp-profile', 'exp-correct', 'exp-target', 'exp-resend']) {
  $(id).addEventListener(['exp-dest', 'exp-quality', 'exp-correct'].includes(id) ? 'input' : 'change', () => { clearTimeout(expTimer); expTimer = setTimeout(expPreview, 200); });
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
  const targets = sel.size > 1 ? view.filter((p) => sel.has(p.id)) : view;
  dngIds = targets.map((p) => p.id);
  let n, bytes;
  try { [n, bytes] = await invoke('dng_plan', { ids: dngIds }); } catch (err) { return toast(err); }
  if (!n) return toast('Inga RAW-filer att konvertera bland bilderna som visas (DNG-filer hoppas över).');
  // Förlustfri DNG blev 51–102 % av originalet i provet (Fuji runt 60 %, Canon runt 85 %); en grov uppskattning.
  $('dng-summary').textContent = `${n} RAW-fil${n > 1 ? 'er' : ''} bland ${sel.size > 1 ? 'de markerade' : 'bilderna som visas'}, totalt ${mb(bytes)}. Okomprimerade RAW (t.ex. Fuji) blir ofta 35–50 % mindre; redan komprimerade (CR3, NEF) kan bli större.`;
  $('dng-run').hidden = true; $('dng-problems').replaceChildren(); $('dng-saved').textContent = ''; $('dng-status').textContent = '';
  $('dng-go').hidden = false; $('dng-go').disabled = false; $('dng-stop').hidden = true; $('dng-close').textContent = 'Avbryt'; $('dng-close').hidden = false;
  $('dng').showModal();
};
$('dng-go').onclick = async () => {
  dngRunning = true;
  $('dng-go').hidden = true; $('dng-stop').hidden = false; $('dng-stop').disabled = false; $('dng-close').hidden = true;
  $('dng-run').hidden = false; $('dng-progress').value = 0;
  let r;
  try { r = await invoke('dng_convert', { ids: dngIds }); } catch (err) { r = { converted: 0, bytes_before: 0, bytes_after: 0, stopped: 0, problems: [String(err)] }; }
  dngRunning = false;
  $('dng-status').textContent = `Klart: ${r.converted} konverterade${r.stopped ? `, ${r.stopped} kvar (stoppad)` : ''}${r.problems.length ? `, ${r.problems.length} med problem` : ''}. Originalen ligger i RAW-original.`;
  $('dng-saved').textContent = dngSaved(r.bytes_before, r.bytes_after);
  $('dng-problems').replaceChildren(...r.problems.map((m) => Object.assign(document.createElement('li'), { textContent: m })));
  $('dng-stop').hidden = true; $('dng-close').hidden = false; $('dng-close').textContent = 'Stäng';
  if (r.converted) await openJob($('dir').value);
};
$('dng-stop').onclick = (e) => { e.currentTarget.disabled = true; $('dng-status').textContent = 'Stoppar efter filen som håller på …'; invoke('dng_stop'); };
$('dng-close').onclick = () => $('dng').close();
// Esc stänger inte dialogen medan konverteringen pågår; Stoppa är vägen ut.
$('dng').addEventListener('cancel', (e) => { if (dngRunning) e.preventDefault(); });
window.__TAURI__.event.listen('dng-progress', (e) => {
  const p = e.payload;
  $('dng-progress').max = p.total || 1; $('dng-progress').value = p.done;
  if (p.current && !$('dng-stop').disabled) $('dng-status').textContent = `${p.done + 1} av ${p.total}: ${p.current}`;
  $('dng-saved').textContent = dngSaved(p.bytes_before, p.bytes_after);
});

$('exp-open').onclick = (e) => {
  e.currentTarget.blur();
  if (!all.length) return toast('Öppna ett jobb först');
  const n = view.filter((p) => sel.has(p.id)).length;
  $('exp-sel-label').textContent = `Markerade (${n})`;
  $('exp-view-label').textContent = `Alla som visas (${view.length})`;
  $('exp-sel').disabled = n === 0;
  (n > 1 ? $('exp-sel') : $('exp-view')).checked = true;
  $('exp-progress').hidden = true;
  $('exp').showModal();
  Promise.all([invoke('profiles'), invoke('destinations')]).then(([ps, ds]) => {
    expProfiles = ps;
    expDests = ds;
    const s = $('exp-profile'), keep = s.value;
    s.replaceChildren(new Option('Ingen profil', ''), ...ps.map((p) => new Option(p.name, p.name)));
    s.value = ps.some((p) => p.name === keep) ? keep : '';
    const t = $('exp-target'), keepT = t.value;
    t.replaceChildren(new Option('Mapp på datorn', ''), ...ds.map((d) => new Option(d.name, d.name)));
    t.value = ds.some((d) => d.name === keepT) ? keepT : '';
    expTargetChanged();
  }).catch((e) => toast(`Profiler eller mottagare kunde inte läsas: ${e}`)).finally(expPreview);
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
const clock = (ms) => new Date(ms).toLocaleString('sv-SE', { dateStyle: 'short', timeStyle: 'short' });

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
      try { await invoke('queue_action', { action: 'trust', ids: [], dest: e.dest, fingerprint: e.host_key }); } catch (err) { toast(String(err)); }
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
      if (!confirm(`Alla som har länken kan se bilderna i ${dir || 'Min enhet'} i ${dest}. Skapa länken?`)) return;
      btn.disabled = true;
      try {
        out.value = await invoke('share_link', { dest, dir });
        shareLinks.set(k, out.value);
        out.hidden = false;
        out.select();
        await navigator.clipboard.writeText(out.value).then(() => toast('Länken är kopierad.'), () => {});
      } catch (err) { toast(String(err)); }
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
  try { await invoke('queue_action', { action: 'retry', ids: [], dest: '', fingerprint: '' }); } catch (e) { toast(String(e)); }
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
  } catch (e) { toast(String(e)); return; }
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
  if (!dstCurrent || !confirm(`Ta bort mottagaren ${dstCurrent} och dess sparade lösenord? Historiken över sändningar behålls.`)) return;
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
  try { [s, ds, ps] = await Promise.all([invoke('live_settings'), invoke('destinations'), invoke('profiles')]); } catch (e) { toast(String(e)); return; }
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
}
async function sharpRefresh() {
  try { ({ enabled: sharpOn, left: sharpLeft } = await invoke('sharp_status')); } catch { return; }
  sharpShow();
}
$('sharp').onclick = async (e) => {
  e.currentTarget.blur();
  if (!all.length) return;
  const on = !sharpOn;
  if (on && !confirm('Slå på skärpebedömning för jobbet? Bilderna bedöms i bakgrunden när inget annat behöver datorn. Bedömningen flaggar bara bilder att granska; den ändrar aldrig betyg, val eller avvisning.')) return;
  try { ({ enabled: sharpOn, left: sharpLeft } = await invoke('set_sharp', { on })); } catch (err) { toast(String(err)); }
  sharpShow();
};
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
  // Startbilden stängs när mappen är öppnad (eller direkt om ingen mapp angavs), också om något gick fel.
  const ready = () => invoke('app_ready').catch(() => {});
  const m = args.indexOf('--video-matrix');
  if (m >= 0 && args[m + 1]) { ready(); return runMatrix(args[m + 1]); }
  const d = args.find((a) => !a.startsWith('--'));
  if (!d) return ready();
  try { await openJob(d); } finally { ready(); }
  if (args.includes('--loupe') && view.length) setMode('loupe');
  if (args.includes('--zoom') && view.length) { setMode('loupe'); toggleZoom(); } // för tester utan tangentbord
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
