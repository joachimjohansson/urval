// URVAL-EDITOR-BUILD
// Redigeringsläget för utseendet. Läggs in i fönstret bara av det egna bygget (feature `editor`, package.ps1 -Editor).
// Ändringarna ligger ovanpå programmets CSS och sparas som en fil (urval-stil.css) att föra in i style.css.
// Använder gränssnittets egna funktioner (app.js): $, invoke, toast.
(() => {
  const STORE = 'ui-edits';
  const el = (tag, props = {}, ...children) => {
    const e = Object.assign(document.createElement(tag), props);
    e.append(...children);
    return e;
  };
  const button = (text, onclick, props = {}) => el('button', { type: 'button', textContent: text, onclick, ...props });

  // rules[väljare] = { all, dark, light: {egenskap: värde}, note }. Färger gäller ett tema, mått båda.
  const empty = () => ({ rules: {}, vars: { dark: {}, light: {} }, css: '' });
  let state = empty();
  try { state = { ...empty(), ...JSON.parse(localStorage.getItem(STORE)) }; } catch { /* börja om */ }
  let committed = JSON.stringify(state), selected = null, picking = false;
  const history = [];
  const theme = () => document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';

  const SIZES = [['font-size', 'Textstorlek', 8, 32], ['padding', 'Luft inuti', 0, 40], ['margin', 'Luft utanför', 0, 40], ['gap', 'Mellanrum', 0, 40],
    ['border-radius', 'Hörn', 0, 30], ['width', 'Bredd'], ['height', 'Höjd'], ['font-weight', 'Tjocklek'], ['order', 'Ordning']];
  const COLORS = [['color', 'Text'], ['background-color', 'Bakgrund'], ['border-color', 'Kant']];

  const sheet = el('style', { id: 'ui-edits' });
  const declarations = (props, mark) => Object.entries(props).map(([k, v]) => `  ${k}: ${v}${mark};`).join('\n');
  // forFile: utan !important och utan skyddet för den egna panelen, med antal träffar och kommentarer.
  function build(forFile) {
    const mark = forFile ? '' : ' !important';
    const out = [];
    for (const t of ['dark', 'light']) {
      if (Object.keys(state.vars[t]).length) out.push(`:root[data-theme="${t}"] {\n${declarations(state.vars[t], mark)}\n}`);
    }
    for (const [selector, rule] of Object.entries(state.rules)) {
      const target = forFile ? selector : `:is(${selector}):not(#ui-editor, #ui-editor *)`;
      if (forFile) {
        const note = rule.note.trim().replaceAll('*/', '* /');
        out.push(`/* ${selector}: ${count(selector)} element när filen sparades${note ? `\n   Kommentar: ${note}` : ''} */`);
      }
      for (const t of ['all', 'dark', 'light']) {
        if (Object.keys(rule[t]).length) out.push(`${t === 'all' ? '' : `:root[data-theme="${t}"] `}${target} {\n${declarations(rule[t], mark)}\n}`);
      }
    }
    if (state.css.trim()) out.push(`${forFile ? '/* Egen CSS */\n' : ''}${state.css.trim()}`);
    return out.join('\n\n');
  }
  const total = el('p', { className: 'hint' });
  const count = (selector) => [...document.querySelectorAll(selector)].filter((e) => !panel.contains(e)).length;

  function apply() {
    sheet.textContent = build(false);
    localStorage.setItem(STORE, JSON.stringify(state));
    const changed = Object.keys(state.rules).length + Object.keys(state.vars.dark).length + Object.keys(state.vars.light).length + (state.css.trim() ? 1 : 0);
    total.textContent = `Filen får alla ändringar (${changed} just nu). De ligger kvar i programmet tills du väljer Rensa.`;
  }
  // En ångring per färdig ändring, inte per steg i ett reglage.
  function commit() {
    const now = JSON.stringify(state);
    if (now === committed) return;
    history.push(committed);
    committed = now;
  }
  function set(bucket, name, value) {
    if (value) bucket[name] = value; else delete bucket[name];
    apply();
  }
  function rule(selector) {
    return state.rules[selector] ??= { all: {}, dark: {}, light: {}, note: '' };
  }
  function tidy() {
    for (const [s, r] of Object.entries(state.rules)) {
      if (!r.note.trim() && !['all', 'dark', 'light'].some((t) => Object.keys(r[t]).length)) delete state.rules[s];
    }
  }

  // ---------- väljare ----------
  // Klasser som bara visar ett tillfälligt läge ska inte ingå i väljaren.
  const PASSING = new Set(['on', 'sel', 'cur', 'open', 'busy', 'drag', 'selected', 'current', 'active', 'leaf', 'expanded', 'mixed', 'failed', 'reject', 'writing', 'red', 'yellow', 'green', 'blue', 'purple']);
  const part = (e) => e.tagName.toLowerCase() + [...e.classList].filter((c) => !PASSING.has(c)).map((c) => `.${CSS.escape(c)}`).join('');
  // Aldrig nth-child eller löpande id (cell-4): rutnätet, trädet och listorna ritas om.
  const fixed = (e) => !!e.id && !/\d$/.test(e.id);
  function selectors(e) {
    const out = [];
    if (fixed(e)) out.push(`#${CSS.escape(e.id)}`);
    let anchor = e.parentElement;
    while (anchor && !fixed(anchor)) anchor = anchor.parentElement;
    if (anchor && anchor !== document.body) {
      const parent = e.parentElement;
      if (parent !== anchor && part(parent).includes('.')) out.push(`#${CSS.escape(anchor.id)} ${part(parent)} > ${part(e)}`);
      out.push(`#${CSS.escape(anchor.id)} ${part(e)}`);
    }
    out.push(part(e));
    return [...new Set(out)];
  }

  // ---------- panelen ----------
  document.head.append(el('style', { textContent: `
    #ui-editor { position: fixed; inset: 56px 8px auto auto; margin: 0; width: 300px; max-height: calc(100dvh - 72px); overflow: auto; padding: 10px;
      background: var(--dialog); color: var(--text); border: 1px solid var(--field-line); border-radius: 10px; box-shadow: 0 8px 28px #0006; font: 13px system-ui; }
    #ui-editor.left { inset: 56px auto auto 8px; }
    #ui-editor.small > :not(header) { display: none; }
    #ui-editor header, #ui-editor .line { display: flex; align-items: center; gap: 6px; margin: 4px 0; }
    #ui-editor header b { flex: 1; }
    #ui-editor .line > span { width: 90px; flex: none; color: var(--muted); }
    #ui-editor input[type=text], #ui-editor select, #ui-editor textarea { flex: 1; min-width: 0; font: inherit; }
    #ui-editor textarea { width: 100%; box-sizing: border-box; min-height: 48px; resize: vertical; }
    #ui-editor input[type=range] { width: 90px; flex: none; padding: 0; }
    #ui-editor input[type=color] { width: 30px; height: 24px; flex: none; padding: 0; }
    #ui-editor button { padding: 3px 8px; font: inherit; }
    #ui-editor .hint { color: var(--muted); margin: 4px 0; }
    #ui-hover { position: fixed; inset: auto; margin: 0; padding: 0; border: 2px solid #ff2d95; background: #ff2d9522; pointer-events: none; overflow: visible; }
  ` }), sheet);

  const body = el('div');
  const panel = el('div', { id: 'ui-editor', popover: 'manual' });
  const hover = el('div', { id: 'ui-hover', popover: 'manual' });
  const pickButton = button('Peka på något', () => setPicking(!picking));
  panel.append(
    el('header', {}, el('b', { textContent: 'Utseende' }),
      button('⇆', () => panel.classList.toggle('left'), { title: 'Byt sida' }),
      button('–', () => panel.classList.toggle('small'), { title: 'Fäll ihop' }),
      button('✕', () => show(false), { title: 'Stäng (Ctrl+Skift+U)' })),
    body);
  // Händelser i panelen får inte nå dialogen den ligger i eller programmets tangenter.
  for (const type of ['click', 'dblclick', 'keydown', 'keyup', 'pointerdown', 'mousedown', 'input', 'change', 'contextmenu']) {
    panel.addEventListener(type, (e) => e.stopPropagation());
  }

  function textLine(label, value, placeholder, onValue, ...extra) {
    const input = el('input', { type: 'text', value, placeholder, ariaLabel: label, oninput: () => onValue(input.value.trim()), onchange: commit });
    return el('div', { className: 'line' }, el('span', { textContent: label }), input, ...extra.map((make) => make(input)));
  }
  const slider = (min, max, current, onValue) => (input) => el('input', { type: 'range', min, max, value: parseFloat(current) || min, ariaLabel: input.ariaLabel,
    oninput: (e) => { input.value = `${e.target.value}px`; onValue(input.value); }, onchange: commit });
  // Färgväljaren klarar bara #rrggbb; genomskinlighet skrivs i textfältet.
  const picker = (current, onValue) => (input) => el('input', { type: 'color', value: hex(current), ariaLabel: input.ariaLabel,
    oninput: (e) => { input.value = e.target.value; onValue(input.value); }, onchange: commit });
  function hex(value) {
    if (/^#[0-9a-f]{6}$/i.test(value)) return value;
    const n = value.match(/^rgba?\((\d+), (\d+), (\d+)/);
    return n ? `#${n.slice(1).map((x) => (+x).toString(16).padStart(2, '0')).join('')}` : '#000000';
  }

  function variableNames() {
    const names = new Set();
    for (const s of document.styleSheets) {
      for (const r of s.cssRules) {
        if (r.selectorText?.startsWith(':root') && s.ownerNode !== sheet) for (const p of r.style) if (p.startsWith('--')) names.add(p);
      }
    }
    return [...names];
  }

  let showVars = false;
  function render() {
    const t = theme();
    const items = [el('div', { className: 'line' }, pickButton), el('p', { className: 'hint', textContent: 'Alt-klick väljer också, även i menyer.' })];
    if (selected && selected.element.isConnected) {
      const { element, selector } = selected;
      const select = el('select', { ariaLabel: 'Väljare', onchange: () => { selected.selector = select.value; render(); } },
        ...selectors(element).map((s) => el('option', { value: s, textContent: s })));
      select.value = selector;
      const r = state.rules[selector];
      const style = getComputedStyle(element);
      const put = (bucket, name) => (v) => set(rule(selector)[bucket], name, v);
      const hidden = el('input', { type: 'checkbox', checked: r?.all.display === 'none', disabled: element === document.body || element === document.documentElement,
        onchange: () => { put('all', 'display')(hidden.checked ? 'none' : ''); commit(); } });
      const note = el('textarea', { value: r?.note ?? '', placeholder: 'Kommentar, t.ex. "flytta upp till verktygsraden"', ariaLabel: 'Kommentar',
        oninput: () => { rule(selector).note = note.value; apply(); }, onchange: commit });
      items.push(
        el('div', { className: 'line' }, select, button('↑', () => pick(element.parentElement), { title: 'Välj det omslutande', disabled: !element.parentElement })),
        el('p', { className: 'hint', textContent: `Gäller ${count(selector)} element. Färger gäller ${t === 'light' ? 'ljust' : 'mörkt'} tema.` }),
        ...SIZES.map(([name, label, min, max]) => textLine(label, r?.all[name] ?? '', style.getPropertyValue(name), put('all', name),
          ...(max ? [slider(min, max, r?.all[name] ?? style.getPropertyValue(name), put('all', name))] : []))),
        ...COLORS.map(([name, label]) => textLine(label, r?.[t][name] ?? '', style.getPropertyValue(name), put(t, name),
          picker(r?.[t][name] ?? style.getPropertyValue(name), put(t, name)))),
        el('div', { className: 'line' }, el('label', {}, hidden, ' Dölj')),
        note);
    }
    const root = getComputedStyle(document.documentElement);
    const vars = el('details', { open: showVars, ontoggle: () => { showVars = vars.open; } }, el('summary', { textContent: `Färger och mått för ${t === 'light' ? 'ljust' : 'mörkt'} tema` }),
      ...variableNames().map((name) => {
        const value = root.getPropertyValue(name).trim();
        const put = (v) => set(state.vars[t], name, v);
        return textLine(name.slice(2), state.vars[t][name] ?? '', value, put, ...(/^#[0-9a-f]{6}$/i.test(value) ? [picker(value, put)] : []));
      }));
    const css = el('textarea', { value: state.css, placeholder: 'Egen CSS', ariaLabel: 'Egen CSS', oninput: () => { state.css = css.value; apply(); }, onchange: commit });
    items.push(vars, css,
      el('div', { className: 'line' },
        button('Ångra', () => {
          if (!history.length) return toast('Inget att ångra.');
          committed = history.pop();
          state = JSON.parse(committed);
          apply();
          render();
        }),
        button('Rensa', async () => {
          if (!await confirm('Rensa alla utseendeändringar i programmet? En sparad fil ligger kvar tills du sparar igen.')) return;
          state = empty();
          commit();
          apply();
          render();
        }),
        button('Spara fil', save)),
      total);
    body.replaceChildren(...items);
  }

  async function save() {
    tidy();
    let version = '';
    try { version = await window.__TAURI__.app.getVersion(); } catch { /* utan version */ }
    const head = `/* Urval ${version}: utseendeändringar, sparade ${new Date().toLocaleString('sv-SE')} i ${theme() === 'light' ? 'ljust' : 'mörkt'} tema.\n   Förs in i app/ui/style.css (utan !important). */`;
    try { toast(`Sparad: ${await invoke('style_save', { text: `${head}\n\n${build(true)}\n` })}`, 8000); } catch (err) { toast(String(err), 8000); }
  }

  // ---------- peka ----------
  function setPicking(on) {
    picking = on;
    pickButton.textContent = on ? 'Klicka på något (Esc avbryter)' : 'Peka på något';
    if (!on) hover.hidePopover();
  }
  function pick(element) {
    if (!element) return;
    tidy();
    selected = { element, selector: selectors(element)[0] };
    panel.classList.remove('small');
    render();
  }
  const isOpen = () => panel.isConnected;
  const aimed = (e) => isOpen() && (picking || e.altKey) && e.target instanceof Element && !panel.contains(e.target);
  // Fångas före programmet: att peka på en bild får inte markera den.
  for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'dblclick', 'contextmenu']) {
    addEventListener(type, (e) => {
      if (!aimed(e)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (type === 'pointerdown' && e.button === 0) pick(e.target);
      if (type === 'pointerup') setTimeout(() => setPicking(false));
    }, true);
  }
  addEventListener('mousemove', (e) => {
    if (!aimed(e)) { if (isOpen()) hover.hidePopover(); return; }
    const r = e.target.getBoundingClientRect();
    Object.assign(hover.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width - 4}px`, height: `${r.height - 4}px` });
    if (!hover.matches(':popover-open')) hover.showPopover();
  }, true);
  addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.shiftKey && e.code === 'KeyU') show(!isOpen());
    else if (e.key === 'Escape' && picking) setPicking(false);
    else return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);

  // ---------- visa ----------
  // En modal dialog gör allt utanför sig oklickbart, så panelen flyttar in i den översta.
  const modals = [];
  function place() {
    if (!isOpen()) return;
    const host = modals.findLast((d) => d.open) ?? document.body;
    host.append(panel, hover);
    panel.showPopover();
  }
  const showModal = HTMLDialogElement.prototype.showModal;
  HTMLDialogElement.prototype.showModal = function () {
    showModal.call(this);
    modals.push(this);
    this.addEventListener('close', () => { modals.splice(modals.lastIndexOf(this), 1); place(); }, { once: true });
    place();
  };
  function show(on) {
    if (!on) { setPicking(false); panel.remove(); hover.remove(); return; }
    if (!isOpen()) { document.body.append(panel, hover); place(); }
    panel.classList.remove('small');
    render();
  }
  // Temabyte byter vilka färger panelen visar.
  new MutationObserver(() => { if (isOpen()) render(); }).observe(document.documentElement, { attributeFilter: ['data-theme'] });

  $('settings-open').before(button('Redigera utseende…', () => show(true), { id: 'ui-editor-open', title: 'Ctrl+Skift+U' }));
  apply();
})();
