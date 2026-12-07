// URVAL-FACES-BUILD
// Ansiktsförslag. Läggs in i fönstret bara av det egna bygget (feature `faces`); den raden ovan stoppar publicering.
// Använder gränssnittets egna funktioner (app.js): invoke, toast, filt, changeFilter, refreshPhotos.
(() => {
  const el = (tag, props = {}, ...children) => {
    const e = Object.assign(document.createElement(tag), props);
    e.append(...children);
    return e;
  };
  const button = (text, onclick, props = {}) => el('button', { type: 'button', textContent: text, onclick, ...props });
  const fail = (e) => toast(String(e), 8000);

  document.head.append(el('style', { textContent: `
    #people form { max-height: calc(100dvh - 80px); }
    #people-list { overflow: auto; display: grid; gap: 14px; }
    #people-list section { display: grid; gap: 6px; border-bottom: 1px solid var(--line); padding-bottom: 12px; }
    #people-list .row { justify-content: flex-start; flex-wrap: wrap; }
    .face { padding: 0; border: 2px solid transparent; border-radius: 6px; line-height: 0; position: relative; }
    .face img { width: 56px; height: 56px; border-radius: 4px; background: var(--line); }
    .face[aria-pressed="true"] { border-color: var(--accent); }
    .face.unsure::after { content: '?'; position: absolute; right: 2px; bottom: 2px; line-height: 1; padding: 1px 4px; border-radius: 4px; background: var(--dialog); }
  ` }));

  let state = { enabled: false, left: 0, error: null }, people = [], toldError = '';
  const open = new Set(), skipped = new Set(), crops = new Map();
  const key = (f) => `${f.folder}:${f.id}`;
  const ref = (f) => [f.folder, f.id];
  // En grupp känns igen på namnet, onamngivna på sitt första ansikte.
  const groupKey = (g) => g.person || key(g.faces[0]);

  // Samma väg in från statusraden och Verktyg-menyn.
  async function openFaces() {
    if (!all.length) return toast('Öppna ett jobb med bilder först.');
    if (!state.enabled) {
      if (!await confirm('Slå på ansiktsförslag för jobbet? Det är bearbetning av biometriska uppgifter, avsedd för dina egna privata bilder. Avtrycken sparas bara på den här datorn, utanför jobbmappen. Inget namn skrivs förrän du namnger.')) return;
      try { await invoke('faces_set', { on: true }); } catch (err) { return fail(err); }
      await poll();
    }
    show();
  }
  const status = button('Ansikten: av', () => { status.blur(); openFaces(); }, { id: 'faces', className: 'link', title: 'Ansiktsförslag: personer i jobbet' });
  $('sharp').after(status);
  $('settings-open').before(button('Ansiktsförslag…', openFaces, { id: 'faces-open' }));

  async function poll() {
    if (!all.length) return;
    try { state = await invoke('faces_status'); } catch { return; }
    paintStatus();
    if (state.error && state.error !== toldError) { toldError = state.error; toast(`Ansiktsförslagen: ${state.error}`, 8000); }
  }
  function paintStatus() {
    status.textContent = !state.enabled ? 'Ansikten: av' : state.left ? `Ansikten: ${state.left} kvar` : 'Ansikten: på';
  }
  setInterval(poll, 2000);
  window.__TAURI__.event.listen('faces-progress', (e) => { state.left = e.payload; paintStatus(); });

  const list = el('div', { id: 'people-list' });
  const note = el('p', { className: 'muted' });
  const dialog = el('dialog', { id: 'people', className: 'wide' }, el('form', { method: 'dialog' },
    el('h2', { textContent: 'Personer i jobbet' }), note, list,
    el('div', { className: 'row' },
      button('Stäng av för jobbet', async () => {
        try { await invoke('faces_set', { on: false }); } catch (err) { return fail(err); }
        dialog.close();
        poll();
      }),
      el('span', { className: 'grow' }), button('Uppdatera', () => load()), el('button', { value: 'close', textContent: 'Stäng' }))));
  // Enter i ett namnfält får inte stänga dialogen.
  dialog.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.matches('input')) e.preventDefault(); });
  dialog.addEventListener('close', () => { for (const url of crops.values()) URL.revokeObjectURL(url); crops.clear(); });
  document.body.append(dialog);

  async function show() {
    open.clear();
    skipped.clear();
    list.replaceChildren();
    note.textContent = 'Läser…';
    dialog.showModal();
    await load();
  }

  async function load() {
    try { people = await invoke('faces_people'); } catch (err) { return fail(err); }
    paint();
  }

  async function change(command, args) {
    try { await invoke(command, args); } catch (err) { return fail(err); }
    await refreshPhotos();
    await load();
  }

  function paint() {
    const scroll = list.scrollTop;
    const shown = people.filter((g) => !skipped.has(groupKey(g)));
    note.textContent = `${shown.length ? 'Skriv ett namn för att sätta det på gruppens bilder. Kontrollera ansiktena först: förslagen kan vara fel.' : 'Inga grupper att visa än.'}${state.left ? ` ${state.left} bilder återstår att analysera.` : ''}`;
    list.replaceChildren(...shown.map(section));
    list.scrollTop = scroll;
  }

  function section(g) {
    const id = groupKey(g);
    const expanded = open.has(id);
    const confirmed = g.faces.filter((f) => f.confirmed), unsure = g.faces.filter((f) => !f.confirmed);
    const selected = new Set();
    const images = [];
    // Förslagen visas alla även hopfällt, så att man ser vad man bekräftar.
    const visible = expanded ? g.faces : g.person ? [...confirmed.slice(0, 10), ...unsure] : g.faces.slice(0, 10);
    const faces = visible.map((f) => {
      const img = el('img', { alt: 'Ansikte' });
      if (crops.has(key(f))) img.src = crops.get(key(f));
      images.push([f, img]);
      const suggestion = !!g.person && !f.confirmed;
      const b = button('', () => {
        if (!expanded) { open.add(id); return paint(); }
        selected.has(f) ? selected.delete(f) : selected.add(f);
        b.setAttribute('aria-pressed', String(selected.has(f)));
      }, { className: `face${suggestion ? ' unsure' : ''}`, title: suggestion ? 'Förslag, inte bekräftat' : '' });
      b.append(img);
      return b;
    });
    loadCrops(images);

    const name = el('input', { value: g.person, placeholder: 'Namn', ariaLabel: 'Namn på personen' });
    // I en namngiven grupp ändrar namnfältet bara bekräftade ansikten; förslagen bekräftas för sig.
    const save = async () => {
      const value = name.value.trim();
      if (value === g.person) return;
      if (!value && !await confirm(`Ta bort namnet ${g.person} från gruppens bilder?`)) return;
      change('faces_name', { faces: (g.person ? confirmed : g.faces).map(ref), name: value });
    };
    name.onkeydown = (e) => { if (e.key === 'Enter') save(); };

    const count = new Set(g.faces.map((f) => f.photo)).size;
    const head = el('div', { className: 'row' },
      el('b', { textContent: `${g.person ? `${g.person} · ` : ''}${count} ${count === 1 ? 'bild' : 'bilder'}` }),
      button('Visa bilderna', () => {
        dialog.close();
        changeFilter(() => { clearFilters(); filt.ids = new Set(g.faces.map((f) => f.photo)); });
        if (mode !== 'grid') setMode('grid');
        ensureVisible();
        grid.focus();
      }),
      button(expanded ? 'Fäll ihop' : `Alla ${g.faces.length} ansikten`, () => { expanded ? open.delete(id) : open.add(id); paint(); }));
    // Knapparna ligger under ansiktena, där man är när man har tittat igenom dem.
    const actions = el('div', { className: 'row' }, name, button('Namnge', save));
    if (g.person && unsure.length) actions.append(button(`Bekräfta ${unsure.length} förslag`, () => change('faces_name', { faces: unsure.map(ref), name: g.person })));
    actions.append(button('Hoppa över', () => { skipped.add(id); paint(); }));

    const out = el('section', {}, head, el('div', { className: 'row' }, ...faces), actions);
    if (expanded) {
      const other = el('input', { placeholder: 'Annat namn', ariaLabel: 'Flytta markerade till namn' });
      const picked = () => { if (!selected.size) toast('Klicka på ansiktena först.'); return [...selected].map(ref); };
      const move = () => { const chosen = picked(), value = other.value.trim(); if (chosen.length && value) change('faces_name', { faces: chosen, name: value }); };
      other.onkeydown = (e) => { if (e.key === 'Enter') move(); };
      out.append(el('div', { className: 'row' },
        el('span', { className: 'muted', textContent: 'Markerade ansikten:' }), other, button('Flytta', move),
        button('Hör inte hit', () => { const chosen = picked(); if (chosen.length) change('faces_exclude', { faces: chosen }); })));
    }
    return out;
  }

  async function loadCrops(images) {
    const missing = images.filter(([f]) => !crops.has(key(f)));
    if (!missing.length) return;
    let bytes;
    try { bytes = await invoke('faces_crops', { faces: missing.map(([f]) => ref(f)) }); } catch (err) { return fail(err); }
    missing.forEach(([f, img], i) => {
      if (!crops.has(key(f))) crops.set(key(f), URL.createObjectURL(new Blob([new Uint8Array(bytes[i])], { type: 'image/jpeg' })));
      img.src = crops.get(key(f));
    });
  }

  const settings = $('settings').querySelector('form');
  settings.insertBefore(el('fieldset', {},
    el('legend', { textContent: 'Ansiktsdata' }),
    el('p', { className: 'muted', textContent: 'Avtryck och utsnitt sparas bara på den här datorn, utanför jobbmapparna. Radering gäller alla jobb. Namn som redan står i bilderna ligger kvar.' }),
    el('div', { className: 'row' }, button('Radera alla ansiktsdata', async () => {
      if (!await confirm('Radera alla ansiktsdata för alla jobb? Det går inte att ångra.')) return;
      try { await invoke('faces_delete_all'); } catch (err) { return fail(err); }
      toast('Ansiktsdata raderade.');
      poll();
    }))), settings.lastElementChild);
})();
