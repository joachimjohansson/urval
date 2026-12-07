// Översättningslagret. Gränssnittets texter skrivs på svenska i index.html och app.js; här översätts de i webbläsaren
// mot tabellen TR (genereras av tools/build_i18n.py ur tools/tr/*.py). Strängar med {0}, {1} … är mallar:
// siffror och namn plockas ur den svenska texten och sätts in i den översatta mallen.
// Det som saknas i tabellen visas på svenska. Språket sparas i localStorage ("lang"); byte sker med omladdning.
(() => {
  const SUPPORTED = ['sv', 'en', 'de', 'fr', 'es', 'it', 'el'];
  const stored = (() => { try { return localStorage.getItem('lang'); } catch { return null; } })();
  const detect = () => {
    const l = (navigator.language || 'en').slice(0, 2).toLowerCase();
    return SUPPORTED.includes(l) ? l : 'en';
  };
  const lang = SUPPORTED.includes(stored) ? stored : detect();
  window.__lang = lang;
  window.__langs = [['sv', 'Svenska'], ['en', 'English'], ['de', 'Deutsch'], ['fr', 'Français'], ['es', 'Español'], ['it', 'Italiano'], ['el', 'Ελληνικά']];
  window.setLang = (l) => { try { localStorage.setItem('lang', l); } catch { /* bara den här gången */ } location.reload(); };
  document.documentElement.lang = lang;
  if (lang === 'sv' || !window.TR?.[lang]) return;

  const dict = window.TR[lang];
  const norm = (s) => s.replace(/\s+/g, ' ').trim();
  const exact = new Map();
  const patterns = [];
  const esc = (s) => s.replace(/[.*+?^$()|[\]\\]/g, '\\$&');
  for (const [sv0, to] of Object.entries(dict)) {
    const sv = norm(sv0);
    if (/\{\d\}/.test(sv)) {
      const re = new RegExp(`^${esc(sv).replace(/\{(\d)\}/g, '(.*?)')}$`, 's');
      patterns.push({ re, to, order: [...sv.matchAll(/\{(\d)\}/g)].map((m) => +m[1]), len: sv.replace(/\{\d\}/g, '').length });
    } else exact.set(sv, to);
  }
  patterns.sort((a, b) => b.len - a.len); // de mest specifika mallarna först

  function lookup(key, depth) {
    const hit = exact.get(key);
    if (hit !== undefined) return hit;
    if (depth > 3) return key;
    for (const p of patterns) {
      const m = p.re.exec(key);
      if (!m) continue;
      const vals = {};
      p.order.forEach((n, i) => { vals[n] = tr(m[i + 1], depth + 1); });
      return p.to.replace(/\{(\d)\}/g, (_, n) => vals[n] ?? '');
    }
    return key;
  }
  // Översätter s och behåller blanktecknen i början och slutet.
  function tr(s, depth = 0) {
    const key = norm(s);
    if (!key) return s;
    const r = lookup(key, depth);
    return r === key ? s : `${s.match(/^\s*/)[0]}${r}${s.match(/\s*$/)[0]}`;
  }
  // Strängen kan bestå av flera delar med " · " mellan; översätt delarna var för sig om helheten saknas.
  function trLoose(s) {
    const whole = tr(s);
    if (whole !== s || !s.includes(' · ')) return whole;
    return s.split(' · ').map((x) => tr(x)).join(' · ');
  }

  const ATTRS = ['title', 'placeholder', 'aria-label', 'data-label', 'alt'];
  const SKIP = new Set(['SCRIPT', 'STYLE', 'TEXTAREA']);
  function textNode(n) {
    if (SKIP.has(n.parentNode?.nodeName)) return;
    const v = n.nodeValue;
    if (!v || !v.trim()) return;
    const t = trLoose(v);
    if (t !== v) n.nodeValue = t;
  }
  function element(e) {
    if (e.nodeType !== 1) return;
    for (const a of ATTRS) {
      const v = e.getAttribute?.(a);
      if (v) { const t = trLoose(v); if (t !== v) e.setAttribute(a, t); }
    }
  }
  function walk(root) {
    if (root.nodeType === 3) return textNode(root);
    if (root.nodeType !== 1 || SKIP.has(root.nodeName)) return;
    element(root);
    for (const c of root.childNodes) walk(c);
  }
  window.trText = (s) => trLoose(s);

  const start = () => {
    walk(document.body);
    document.title = tr(document.title);
    new MutationObserver((list) => {
      for (const m of list) {
        if (m.type === 'childList') m.addedNodes.forEach(walk);
        else if (m.type === 'characterData') textNode(m.target);
        else element(m.target);
      }
    }).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ATTRS });
  };
  if (document.body) start(); else document.addEventListener('DOMContentLoaded', start);

  const nativeConfirm = window.confirm.bind(window);
  window.confirm = (m) => nativeConfirm(trLoose(String(m)));
})();
