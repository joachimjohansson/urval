const { invoke } = window.__TAURI__.core;
const BASE = navigator.userAgent.includes('Windows') ? 'http://fotourval.localhost' : 'fotourval://localhost';
const AHEAD = 3, BEHIND = 1, BENCH_STEPS = 500, BENCH_PAUSE_MS = 120;

const $ = (id) => document.getElementById(id);
let folder = '', files = [], cur = 0, dir = 1, gen = 0;
let pre = new Map();            // index -> { ready, p: Promise<HTMLImageElement> }
let samples = [], scan = null, lastStat = null, msg = '';

// full: <img> med hela den inbäddade JPEG:en. screen: nedskalad till fönstret i förväg och ritad på en canvas,
// så att grafikkortet bara behöver ta emot en bild i skärmstorlek (test av hypotesen bakom 48 ms-topparna).
let mode = 'full';

async function loadScreen(url) {
  const blob = await (await fetch(url)).blob();
  const full = await createImageBitmap(blob);
  const dpr = devicePixelRatio, st = $('stage');
  const s = Math.min((st.clientWidth * dpr) / full.width, (st.clientHeight * dpr) / full.height, 1);
  const w = Math.round(full.width * s), h = Math.round(full.height * s);
  const bmp = await createImageBitmap(full, { resizeWidth: w, resizeHeight: h, resizeQuality: 'high' });
  full.close();
  const c = document.createElement('canvas');
  c.width = w; c.height = h;
  c.style.width = `${w / dpr}px`; c.style.height = `${h / dpr}px`;
  c.getContext('2d').drawImage(bmp, 0, 0);
  bmp.close();
  return c;
}

function load(i) {
  let e = pre.get(i);
  if (!e) {
    const url = `${BASE}/preview/${i}?g=${gen}`;
    let p;
    if (mode === 'screen') p = loadScreen(url);
    else { const img = new Image(); img.src = url; p = img.decode().then(() => img); }
    e = { ready: false, p };
    e.p.then(() => (e.ready = true), () => pre.delete(i));
    pre.set(i, e);
  }
  return e;
}

function preload() {
  for (let k = 1; k <= AHEAD; k++) if (files[cur + dir * k] !== undefined) load(cur + dir * k);
  for (let k = 1; k <= BEHIND; k++) if (files[cur - dir * k] !== undefined) load(cur - dir * k);
  for (const i of pre.keys()) if (Math.abs(i - cur) > AHEAD + 2) pre.delete(i);
}

const frame = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));

// Medianavstånd mellan bildrutor, för att kunna rimlighetskontrollera tiderna (60 Hz ≈ 16,7 ms).
async function framePeriod(n = 61) {
  const t = [];
  for (let k = 0; k < n; k++) t.push(await new Promise((r) => requestAnimationFrame(r)));
  return pct(t.slice(1).map((x, k) => x - t[k]), 50);
}

// Tid från tangent (t0) till att bilden är avkodad, insatt och ritad (två bildrutor efter insättning).
async function show(i, t0) {
  const e = load(i), ready = e.ready, g = gen;
  preload();
  let img;
  try { img = await e.p; } catch { msg = `Kunde inte läsa ${files[i]}`; render(); return; }
  if (i !== cur || g !== gen) return;
  $('stage').replaceChildren(img);
  await frame();
  const ms = performance.now() - t0;
  lastStat = await invoke('stat', { id: i });
  samples.push({ i, name: files[i], ms, preloaded: ready, ...(lastStat || {}) });
  render();
}

function step(d, t0) {
  if (!files.length) return Promise.resolve();
  const n = cur + d;
  if (n < 0 || n >= files.length) return Promise.resolve();
  dir = d; cur = n;
  return show(cur, t0);
}

const pct = (a, p) => {
  if (!a.length) return NaN;
  const s = [...a].sort((x, y) => x - y);
  return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))];
};
const f = (x) => (Number.isNaN(x) ? '–' : x.toFixed(1));

function summary() {
  const all = samples.map((s) => s.ms);
  const warm = samples.filter((s) => s.preloaded).map((s) => s.ms);
  const cold = samples.filter((s) => !s.preloaded).map((s) => s.ms);
  return {
    n: all.length,
    all: { p50: pct(all, 50), p95: pct(all, 95), p99: pct(all, 99) },
    preloaded: { n: warm.length, p50: pct(warm, 50), p95: pct(warm, 95) },
    not_preloaded: { n: cold.length, p50: pct(cold, 50), p95: pct(cold, 95) },
  };
}

function scanSummary() {
  if (!scan) return null;
  const by = {};
  for (const r of scan) {
    if (!r.Ok) continue;
    const s = r.Ok, k = s.camera;
    (by[k] ||= { files: 0, ratio: [], extract: [], read: [], sizes: new Set() });
    by[k].files++;
    by[k].ratio.push(Math.max(s.width, s.height) / Math.max(s.raw_width, s.raw_height));
    by[k].extract.push(s.extract_ms);
    by[k].read.push(s.read_ms);
    by[k].sizes.add(`${s.width}x${s.height} av ${s.raw_width}x${s.raw_height}`);
  }
  const out = {};
  for (const [k, v] of Object.entries(by)) {
    out[k] = {
      files: v.files,
      sizes: [...v.sizes],
      min_ratio: Math.min(...v.ratio),
      extract_p50: pct(v.extract, 50), extract_p95: pct(v.extract, 95),
      read_p50: pct(v.read, 50), read_p95: pct(v.read, 95),
      passes_r2: Math.min(...v.ratio) >= 0.9 && pct(v.extract, 95) <= 15,
    };
  }
  return { errors: scan.filter((r) => r.Err).map((r) => r.Err), cameras: out };
}

function render() {
  const s = summary(), st = lastStat;
  const lines = [];
  if (files.length) lines.push(`${cur + 1}/${files.length}  ${files[cur]}`);
  if (st) {
    const ratio = Math.max(st.width, st.height) / Math.max(st.raw_width, st.raw_height);
    lines.push(`Kamerans inbäddade JPEG ${st.width}×${st.height}  (sensor ${st.raw_width}×${st.raw_height}, ${(ratio * 100).toFixed(0)} %)`);
    lines.push(`${st.camera}  läsning ${f(st.read_ms)} ms  utläsning ${f(st.extract_ms)} ms`);
  }
  lines.push(`Bildbyten n=${s.n}  p50 ${f(s.all.p50)}  p95 ${f(s.all.p95)}  p99 ${f(s.all.p99)} ms`);
  lines.push(`  förladdade n=${s.preloaded.n}  p95 ${f(s.preloaded.p95)} ms   ej förladdade n=${s.not_preloaded.n}  p95 ${f(s.not_preloaded.p95)} ms`);
  const sc = scanSummary();
  if (sc) for (const [k, v] of Object.entries(sc.cameras))
    lines.push(`R2 ${k}: ${v.files} filer, minsta andel ${(v.min_ratio * 100).toFixed(0)} %, utläsning p95 ${f(v.extract_p95)} ms → ${v.passes_r2 ? 'GODKÄND' : 'EJ GODKÄND'}`);
  if (sc?.errors.length) lines.push(`R2 fel: ${sc.errors.length} filer`);
  if (msg) lines.push(msg);
  $('hud').textContent = lines.join('\n');
}

async function open(d) {
  folder = d.trim();
  try { files = await invoke('open_folder', { dir: folder }); } catch (e) { msg = `Fel: ${e}`; render(); return; }
  gen++; pre = new Map(); samples = []; scan = null; lastStat = null; cur = 0; dir = 1;
  msg = files.length ? '' : 'Inga RAW-filer i mappen.';
  if (files.length) await show(0, performance.now());
  render();
}

async function runScan() {
  msg = `Analyserar ${files.length} filer…`; render();
  scan = await invoke('scan_all');
  msg = ''; render();
}

// Simulerar att fotografen håller inne →: vänder vid ändarna, BENCH_PAUSE_MS mellan byten.
async function runBench() {
  for (let k = 0; k < BENCH_STEPS && files.length > 1; k++) {
    if (cur + dir < 0 || cur + dir >= files.length) dir = -dir;
    await step(dir, performance.now());
    await new Promise((r) => setTimeout(r, BENCH_PAUSE_MS));
  }
}

async function save() {
  const report = {
    when: new Date().toISOString(), folder, files: files.length, mode, import_load: await invoke('import_stats'),
    ua: navigator.userAgent, screen: [screen.width, screen.height, devicePixelRatio],
    frame_period_ms: await framePeriod(), focused: document.hasFocus(), visibility: document.visibilityState,
    settings: { AHEAD, BEHIND, BENCH_STEPS, BENCH_PAUSE_MS },
    r1: summary(), r2: scanSummary(), samples,
    event_timing: { keydowns_over_16ms: eventTiming.length, p50: pct(eventTiming.map((e) => e.duration), 50),
      p95: pct(eventTiming.map((e) => e.duration), 95), entries: eventTiming },
  };
  msg = `Sparad: ${await invoke('save_report', { json: JSON.stringify(report, null, 2) })}`;
  render();
}

// Event Timing: webbläsarens egen tid från riktig tangent till nästa ritade bildruta (8 ms upplösning, ≥ 16 ms).
// Dubbel rAF ovan visade sig ge < 5 ms i WebView2 trots 60 Hz, så detta är referensen för R1.
const eventTiming = [];
try {
  new PerformanceObserver((list) => {
    for (const e of list.getEntries())
      if (e.name === 'keydown') eventTiming.push({ duration: e.duration, processing: e.processingEnd - e.processingStart });
  }).observe({ type: 'event', durationThreshold: 16, buffered: true });
} catch { /* äldre WebKit saknar Event Timing */ }

document.addEventListener('keydown', (e) => {
  if (e.target === $('dir')) { if (e.key === 'Enter') open($('dir').value); return; }
  if (e.key === 'ArrowRight') step(1, e.timeStamp);
  if (e.key === 'ArrowLeft') step(-1, e.timeStamp);
  if (e.key === 's') save();
});
$('open').onclick = () => open($('dir').value);
$('scan').onclick = runScan;
$('bench').onclick = runBench;
$('save').onclick = save;

(async () => {
  const args = await invoke('startup_args');
  const d = args.find((a) => !a.startsWith('--')), bench = args.includes('--bench');
  mode = (args.find((a) => a.startsWith('--mode=')) || '--mode=full').slice(7);
  document.title = `Fotourval – spik (${mode})`;
  if (!d) return;
  $('dir').value = d;
  await open(d);
  if (bench) { await runScan(); await runBench(); await save(); await invoke('quit'); }
})();
