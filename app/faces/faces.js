// Ansiktsförslag. Läggs in i fönstret av app/src-tauri/src/main.rs.
// Använder gränssnittets egna funktioner (app.js): invoke, toast, filt, changeFilter, refreshPhotos.
(() => {
  const el = (tag, props = {}, ...children) => {
    const e = Object.assign(document.createElement(tag), props);
    e.append(...children);
    return e;
  };
  // Delar som sätts ihop till en mening översätts var för sig (översättningslagret ser annars bara helheten).
  const T = (s) => window.trText?.(s) ?? s;
  const button = (text, onclick, props = {}) => el('button', { type: 'button', textContent: text, onclick, ...props });
  const fail = (e) => toast(String(e), 8000);

  document.head.append(el('style', { textContent: `
    #people { width: calc(100vw - 48px); max-width: 1120px; padding: 0; }
    #people form { height: calc(100dvh - 48px); gap: 0; }
    #people h2 { margin: 0; padding: 22px 24px 4px; }
    #people form > p { margin: 0; padding: 0 24px 14px; }
    #people form > .row:last-child { padding: 14px 24px; border-top: 1px solid var(--line); }
    #people-list { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 12px; padding: 16px 24px; background: var(--bg); }
    #people-list section { display: flex; flex-direction: column; gap: 12px; padding: 16px; border-radius: 12px; background: var(--dialog); }
    #people-list .row { justify-content: flex-start; flex-wrap: wrap; }
    #people-list .head b { margin-right: auto; font-size: var(--fs); }
    #people-list input { width: 220px; }
    #people-list .push { margin-left: auto; }
    #people-list > button { align-self: flex-start; }
    .face { padding: 0; border: 2px solid transparent; border-radius: 11px; line-height: 0; position: relative; background: none; }
    #people-list .row[hidden], #people-list button[hidden] { display: none; }
    .face img { width: 112px; height: 112px; border-radius: 8px; background: var(--line); }
    /* Accentfärg och bock: syns även mot svartvita ansikten. */
    #people .face[aria-pressed="true"] { border-color: var(--accent); background: var(--accent); }
    .face[aria-pressed="true"] img { outline: 1px solid #fff; outline-offset: -1px; }
    :root:not([data-theme="light"]) .face[aria-pressed="true"]::before { color: #141517; }
    .face[aria-pressed="true"]::before { content: '✓'; position: absolute; left: 5px; top: 5px; width: 26px; height: 26px; line-height: 26px; text-align: center; font-size: 16px; font-weight: 700; border: 2px solid #fff; border-radius: 50%; background: var(--accent); color: #fff; z-index: 1; }
    #people-left { font-weight: 600; font-variant-numeric: tabular-nums; }
    .face.unsure::after { content: '?'; position: absolute; right: 5px; bottom: 5px; width: 20px; height: 20px; line-height: 20px; text-align: center; font-weight: 600; border-radius: 50%; background: var(--dialog); }
  ` }));

  let state = { enabled: false, left: 0, upgrade: 0, error: null, auto: false }, people = [], toldError = '', asked = false;
  // Markeringen (picked) gäller ansikten och överlever att listan ritas om.
  const open = new Set(), skipped = new Set(), picked = new Set(), crops = new Map(), limits = new Map();
  // Övriga och Utsorterade kan bli tusentals; utfällda visas de en bit i taget. Hopfälld grupp visar en rad.
  const PAGE = 100, PREVIEW = 8;
  const kind = (g) => g.loose ? 'loose' : g.other ? 'other' : '';
  const key = (f) => `${f.folder}:${f.id}`;
  const ref = (f) => [f.folder, f.id];
  // like: namnet som Övriga är sorterat efter; tomt = i bildernas ordning.
  let uids = 0, anchor = null, syncs = [], names = new Map(), like = '';
  // Visar markeringen i alla grupper utan att rita om listan.
  const sync = () => syncs.forEach((f) => f());
  // Klick markerar ett ansikte, Ctrl-klick lägger till eller tar bort, Skift-klick markerar raden från förra klicket.
  function select(e, face, group, row) {
    const from = anchor?.uid === group.uid ? row.findIndex((f) => key(f) === anchor.key) : -1;
    const to = row.indexOf(face);
    if (e.shiftKey && from >= 0) {
      picked.clear();
      for (const f of row.slice(Math.min(from, to), Math.max(from, to) + 1)) picked.add(key(f));
      return;
    }
    if (e.ctrlKey || e.metaKey) picked.has(key(face)) ? picked.delete(key(face)) : picked.add(key(face));
    else { picked.clear(); picked.add(key(face)); }
    anchor = { uid: group.uid, key: key(face) };
  }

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
  const autoBox = el('input', { type: 'checkbox', onchange: () => setAuto(autoBox.checked) });
  const status = button('Ansikten: av', () => { status.blur(); openFaces(); }, { id: 'faces', className: 'link', title: 'Ansiktsförslag: personer i jobbet' });
  $('sharp').after(status);
  $('settings-open').before(button('Ansiktsförslag…', openFaces, { id: 'faces-open' }));

  async function poll() {
    try { state = await invoke('faces_status'); } catch { return; }
    paintStatus();
    if (state.error && state.error !== toldError) { toldError = state.error; toast(`Ansiktsförslagen: ${state.error}`, 8000); }
    // Frågan ställs en gång, med ett jobb öppet och ingen annan dialog framme.
    if (all.length && state.auto === null && !asked && !document.querySelector('dialog[open]')) {
      asked = true;
      setAuto(await confirm('Slå på ansiktsminnet? Urval analyserar då ansikten i varje mapp du öppnar och föreslår namn på personer du namngett förut. Det är biometriska uppgifter, avsedda för dina egna privata bilder: stäng av det för varje kunduppdrag. Avtrycken sparas bara på den här datorn.'));
    }
  }
  async function setAuto(on) {
    try { await invoke('faces_auto', { on }); } catch (err) { return fail(err); }
    await poll();
  }
  function paintStatus() {
    autoBox.checked = !!state.auto;
    status.textContent = !state.enabled ? 'Ansikten: av' : state.upgrade ? `Ansikten: räknar om ${state.upgrade}` : state.left ? `Ansikten: ${state.left} kvar` : 'Ansikten: på';
  }
  setInterval(poll, 2000);
  window.__TAURI__.event.listen('faces-progress', (e) => { state.left = e.payload; paintStatus(); });

  const list = el('div', { id: 'people-list' });
  const note = el('p', { className: 'muted' });
  const undecided = el('span', { id: 'people-left', role: 'status' });
  const dialog = el('dialog', { id: 'people', className: 'wide' }, el('form', { method: 'dialog' },
    el('h2', { textContent: 'Personer i jobbet' }), note, list,
    el('div', { className: 'row' },
      undecided, el('span', { className: 'grow' }),
      button('Stäng av för jobbet', async () => {
        if (!await confirm('Stäng av för jobbet? Ansiktsavtrycken för jobbet raderas och det går inte att ångra. Namn som redan står i bilderna ligger kvar.')) return;
        try { await invoke('faces_set', { on: false }); } catch (err) { return fail(err); }
        dialog.close();
        poll();
      }, { className: 'quiet' }),
      button('Uppdatera', () => load()), el('button', { value: 'close', textContent: 'Stäng', className: 'primary', autofocus: true }))));
  // Enter i ett namnfält får inte stänga dialogen.
  dialog.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.matches('input')) e.preventDefault(); });
  dialog.addEventListener('close', () => { for (const url of crops.values()) URL.revokeObjectURL(url); crops.clear(); });
  document.body.append(dialog);

  async function show() {
    people = [];
    open.clear();
    skipped.clear();
    picked.clear();
    limits.clear();
    like = '';
    list.replaceChildren();
    note.textContent = 'Läser…';
    undecided.textContent = '';
    dialog.showModal();
    await load();
  }

  async function load() {
    let fresh;
    try { fresh = await invoke('faces_people', { like }); } catch (err) { return fail(err); }
    // En grupp behåller sin plats så länge dialogen är öppen, även när ansikten kommer och går.
    const free = new Set(fresh), kept = [];
    for (const old of people) {
      const had = new Set(old.faces.map(key));
      const shared = (g) => g.faces.filter((f) => had.has(key(f))).length;
      const rest = [...free].filter((g) => kind(g) === kind(old));
      const same = kind(old) ? rest[0]
        : (old.person && rest.find((g) => g.person === old.person)) || rest.filter(shared).sort((a, b) => shared(b) - shared(a))[0];
      if (!same) continue;
      same.uid = old.uid;
      free.delete(same);
      kept.push(same);
    }
    for (const g of free) g.uid = kind(g) || ++uids;
    const rank = (g) => ['', 'other', 'loose'].indexOf(kind(g));
    people = [...kept, ...free].sort((a, b) => rank(a) - rank(b));
    paint();
  }

  async function change(command, args) {
    try { await invoke(command, args); } catch (err) { fail(err); return false; }
    await refreshPhotos();
    await load();
    return true;
  }
  async function name(faces, value) {
    if (await change('faces_name', { faces: faces.map(ref), name: value })) faces.forEach((f) => picked.delete(key(f)));
    paint();
  }
  // Utsorterade ansikten förblir markerade längst ner, där de kan få ett annat namn. Ignorerade (ur Övriga) stannar
  // där de var: de är bara borträknade.
  async function exclude(faces, jump = true) {
    if (jump) open.add('loose');
    if (!await change('faces_exclude', { faces: faces.map(ref) }) || !jump) return;
    const box = list.querySelector('section.loose');
    box?.scrollIntoView({ block: 'nearest' });
    box?.querySelector('input')?.focus();
  }

  // Rutnätet visar bara de här bilderna.
  function showPhotos(ids) {
    dialog.close();
    changeFilter(() => { clearFilters(); filt.ids = new Set(ids); });
    if (mode !== 'grid') setMode('grid');
    ensureVisible();
    grid.focus();
  }

  function paint() {
    const scroll = list.scrollTop;
    const shown = people.filter((g) => !skipped.has(g.uid));
    note.textContent = [
      T(shown.length ? 'Skriv ett namn för att sätta det på gruppens bilder. Kontrollera ansiktena först: förslagen kan vara fel.' : 'Inga grupper att visa än.'),
      state.left && T(`${state.left} bilder återstår att analysera; grupperna kan ändras tills det är klart.`),
      state.upgrade && T(`Den nya modellen räknar om ${state.upgrade} sparade ansikten. Namnen ligger kvar; förslagen blir kompletta när det är klart.`),
    ].filter(Boolean).join(' ');
    // Räknar även dolda grupper: de är inte avgjorda bara för att de är gömda. Utsorterade och ignorerade ansikten
    // räknas inte alls: de ska inte namnges.
    const faces = people.filter((g) => !g.loose).flatMap((g) => g.faces), left = faces.filter((f) => !f.confirmed).length;
    undecided.textContent = !faces.length ? '' : left ? `${left} av ${faces.length} ansikten kvar att namnge` : `Alla ${faces.length} ansikten har namn`;
    syncs = [];
    names = new Map(all.map((p) => [p.id, p.name]));
    list.replaceChildren(...shown.map(section));
    if (skipped.size) list.append(button(`Visa ${skipped.size} ${skipped.size === 1 ? 'dold grupp' : 'dolda grupper'}`, () => { skipped.clear(); paint(); }));
    sync();
    list.scrollTop = scroll;
  }

  function section(g) {
    const expanded = open.has(g.uid);
    const confirmed = g.faces.filter((f) => f.confirmed), unsure = g.faces.filter((f) => !f.confirmed);
    const images = [];
    // Förslagen visas alla även hopfällt, så att man ser vad man bekräftar.
    const limit = limits.get(g.uid) ?? PAGE;
    const visible = expanded ? (kind(g) ? g.faces.slice(0, limit) : g.faces) : g.person ? [...confirmed.slice(0, PREVIEW), ...unsure] : g.faces.slice(0, PREVIEW);
    const faces = visible.map((f) => {
      const img = el('img', { alt: 'Ansikte' });
      if (crops.has(key(f))) img.src = crops.get(key(f));
      images.push([f, img]);
      const suggestion = !!g.person && !f.confirmed;
      const b = button('', (e) => {
        select(e, f, g, visible);
        if (!expanded) { open.add(g.uid); paint(); } else sync();
      }, { className: `face${suggestion ? ' unsure' : ''}`, title: `${names.get(f.photo) ?? ''}\n${T(suggestion ? 'Förslag, inte bekräftat' : 'Ctrl-klick: flera. Skift-klick: en serie.')}\n${T('Dubbelklick: visa bara den bilden.')}` });
      b.ondblclick = () => showPhotos([f.photo]);
      b.setAttribute('aria-pressed', String(picked.has(key(f))));
      b.append(img);
      return b;
    });
    loadCrops(images);

    const count = new Set(g.faces.map((f) => f.photo)).size;
    const faceCount = T(`${g.faces.length} ansikten`);
    const what = g.loose ? `${T('Utsorterade')} · ${faceCount}`
      : g.other ? `${T('Övriga ansikten')} · ${faceCount}`
      : g.person ? `${g.person}${confirmed.length ? ` · ${T(`${confirmed.length} bekräftade`)}` : '?'}${unsure.length ? ` · ${T(`${unsure.length} förslag`)}` : ''}`
        : faceCount;
    const head = el('div', { className: 'row head' },
      el('b', { textContent: `${what} · ${T(`${count} ${count === 1 ? 'bild' : 'bilder'}`)}` }),
      button('Visa bilderna', () => showPhotos(g.faces.map((f) => f.photo)), { className: 'quiet' }),
      button(expanded ? 'Fäll ihop' : `Alla ${g.faces.length} ansikten`, () => { expanded ? open.delete(g.uid) : open.add(g.uid); paint(); }, { className: 'quiet' }));
    const out = el('section', { className: kind(g) }, head);
    if (g.other && g.names.length) {
      const pick = el('select', { id: 'people-like' }, el('option', { value: '', textContent: 'Ingen, visa i tidsordning' }), ...g.names.map((n) => el('option', { value: n, textContent: n })));
      pick.value = like;
      pick.onchange = async () => {
        like = pick.value;
        picked.clear();
        limits.delete(g.uid);
        if (like) open.add(g.uid);
        await load();
        $('people-like')?.focus();
      };
      out.append(el('div', { className: 'row' }, el('label', {}, 'Visa först de som liknar: ', pick)));
      if (like) out.append(el('p', { className: 'muted', textContent: `De mest lika ligger först, men många av dem är ändå någon annan. Kontrollera innan du namnger.` }));
    }
    out.append(el('div', { className: 'row' }, ...faces));
    if (expanded && visible.length < g.faces.length) out.append(el('div', { className: 'row' }, button(`Visa fler (${g.faces.length - visible.length} kvar)`, () => { limits.set(g.uid, limit + PAGE); paint(); })));

    {
      const other = el('input', { placeholder: kind(g) ? 'Namn' : 'Annat namn', ariaLabel: 'Namn på de markerade ansiktena' });
      suggestNames(other);
      const chosen = () => g.faces.filter((f) => picked.has(key(f)));
      const marked = () => { const c = chosen(); if (!c.length) toast('Klicka på ansiktena först.'); return c; };
      const move = () => { const c = marked(), value = other.value.trim(); if (c.length && value) name(c, value); };
      other.onkeydown = (e) => { if (e.key === 'Enter') move(); };
      const label = el('span', { className: 'muted' });
      const row = el('div', { className: 'row marked' }, label, other, button(kind(g) ? 'Namnge' : 'Flytta', move));
      if (!kind(g)) row.append(button('Hör inte hit', () => { const c = marked(); if (c.length) exclude(c); }));
      // Ignorera räknar bort ansikten som inte ska namnges (en docka, en fälg) utan att hoppa i listan; de kan hämtas under Utsorterade.
      if (!g.loose) row.append(button('Ignorera', () => { const c = marked(); if (c.length) exclude(c, false); }));
      syncs.push(() => {
        const n = chosen().length;
        out.querySelectorAll('.face').forEach((b, i) => b.setAttribute('aria-pressed', String(picked.has(key(visible[i])))));
        label.textContent = n ? T(`${n} ${n === 1 ? 'markerat' : 'markerade'}:`) : 'Markera ansikten:';
        row.hidden = !n && !kind(g);
      });
      out.append(row);
    }
    // Knapparna ligger under ansiktena, där man är när man har tittat igenom dem.
    if (!kind(g)) {
      const own = el('input', { value: g.person, placeholder: 'Namn', ariaLabel: 'Namn på personen' });
      suggestNames(own);
      // I en namngiven grupp ändrar namnfältet bara bekräftade ansikten; förslagen bekräftas för sig.
      const save = async () => {
        const value = own.value.trim();
        // En grupp ur minnet har inget bekräftat än: namnet gäller då alla ansikten i den.
        if (confirmed.length ? value === g.person : !value) return;
        if (!value && !await confirm(`Ta bort namnet ${g.person} från gruppens bilder?`)) return;
        name(confirmed.length ? confirmed : g.faces, value);
      };
      own.onkeydown = (e) => { if (e.key === 'Enter') save(); };
      const actions = el('div', { className: 'row' }, own, button('Namnge', save));
      if (g.person && unsure.length) actions.append(button(`Bekräfta ${unsure.length} förslag`, () => name(unsure, g.person), { className: 'primary' }));
      // Dölj gäller hela gruppen och visas därför inte medan ansikten i den är markerade.
      const hide = button('Dölj gruppen', () => { skipped.add(g.uid); paint(); }, { className: 'quiet push' });
      syncs.push(() => { hide.hidden = g.faces.some((f) => picked.has(key(f))); });
      actions.append(hide);
      if (g.person) actions.append(button('Glöm personen', async () => {
        if (!await confirm(`Glöm ${g.person}? Ansiktsavtrycken för namnet raderas i alla mappar och det går inte att ångra. Namnet som redan står i bilderna ligger kvar.`)) return;
        change('faces_forget', { name: g.person });
      }, { className: 'quiet' }));
      out.append(actions);
    }
    if (g.other) {
      const hide = button('Dölj gruppen', () => { skipped.add(g.uid); paint(); }, { className: 'quiet push' });
      syncs.push(() => { hide.hidden = g.faces.some((f) => picked.has(key(f))); });
      out.append(el('div', { className: 'row' }, hide));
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
    el('label', {}, autoBox, ' Analysera ansikten automatiskt och känn igen personer mellan mappar'),
    el('div', { className: 'row' }, button('Radera alla ansiktsdata', async () => {
      if (!await confirm('Radera alla ansiktsdata för alla jobb? Det går inte att ångra. Det automatiska stängs av, och vilka mappar du stängt av glöms.')) return;
      asked = true;
      try { await invoke('faces_delete_all'); } catch (err) { return fail(err); }
      toast('Ansiktsdata raderade.');
      poll();
    }))), settings.lastElementChild);
})();
