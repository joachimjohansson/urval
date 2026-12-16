// Bildfönstret får bara aktuell bild och skickar granskningskommandon till huvudfönstret.
if (location.pathname.endsWith('/external.html')) {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen, emitTo } = window.__TAURI__.event;
  const picture = document.getElementById('picture');
  let latest = -1;
  let displayed = '';
  const base = navigator.userAgent.includes('Windows') ? 'http://fu.localhost' : 'fu://localhost';
  listen('external-photo', async ({ payload: p }) => {
    if (p.revision < latest) return;
    latest = p.revision;
    document.getElementById('name').textContent = p.name || '';
    document.getElementById('marks').textContent = [
      p.flag === 'pick' ? 'Vald' : p.flag === 'reject' ? 'Avvisad' : '',
      p.rating ? '★'.repeat(p.rating) : '',
      { red: 'Röd', yellow: 'Gul', green: 'Grön', blue: 'Blå', purple: 'Lila' }[p.color] ?? ''
    ].filter(Boolean).join(' · ');
    const imageKey = JSON.stringify([p.id, p.version]);
    if (imageKey === displayed) return;
    displayed = imageKey;
    picture.replaceChildren();
    if (p.id == null) { picture.textContent = 'Välj en bild i Urval'; return; }
    if (p.video) {
      try {
        const path = await invoke('video_src', { id: p.id, proxy: false });
        if (imageKey !== displayed) return;
        const video = document.createElement('video');
        video.controls = true;
        // Som i huvudfönstret: kan formatet inte spelas direkt används en uppspelningskopia.
        video.addEventListener('error', async () => {
          try {
            const proxy = await invoke('video_src', { id: p.id, proxy: true });
            if (imageKey === displayed) video.src = convertFileSrc(proxy);
          } catch {
            if (imageKey === displayed) picture.textContent = 'Videon kunde inte visas';
          }
        }, { once: true });
        video.src = convertFileSrc(path);
        picture.append(video);
      } catch {
        if (imageKey === displayed) picture.textContent = 'Videon kunde inte visas';
      }
      return;
    }
    const img = new Image();
    img.alt = p.name;
    img.src = base + '/s/' + p.id + '/' + p.version + '?p=0';
    try {
      await img.decode();
      if (imageKey === displayed) picture.replaceChildren(img);
    } catch {
      if (imageKey === displayed) picture.textContent = 'Förhandsvisningen kunde inte visas';
    }
  }).then(() => emitTo('main', 'external-ready'));
  document.getElementById('fullscreen').onclick = () => invoke('external_fullscreen');
  document.getElementById('close').onclick = () => invoke('external_close');
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); invoke('external_close'); return; }
    if (e.target.closest('button, video') && ['Enter', ' '].includes(e.key)) return;
    const purple = e.ctrlKey && e.key === '5';
    if (e.shiftKey || e.altKey || e.metaKey || (e.ctrlKey && !purple)) return;
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key) && !/^[pxu0-9]$/i.test(e.key)) return;
    e.preventDefault();
    emitTo('main', 'external-key', {
      key: e.key, code: e.code, ctrlKey: e.ctrlKey, shiftKey: e.shiftKey, altKey: e.altKey, metaKey: e.metaKey
    });
  });
} else {
  let externalActive = false, externalLast = '', externalRevision = 0;
  function externalSync(force = false) {
    if (!externalActive) return;
    const p = view[cur];
    const photo = p ? { id: p.id, name: p.name, flag: p.flag, rating: p.rating, color: p.color, video: isVideo(p), version: jobVersion } : { id: null };
    const key = JSON.stringify(photo);
    if (!force && key === externalLast) return;
    externalLast = key;
    window.__TAURI__.core.invoke('external_update', { photo: { ...photo, revision: ++externalRevision } }).catch(() => { externalLast = ''; });
  }
  window.externalSync = externalSync;
  const externalEvents = window.__TAURI__.event;
  const menu = document.getElementById('external-open');
  const setActive = (active) => {
    externalActive = active;
    menu?.setAttribute('aria-pressed', String(active));
  };
  externalEvents.listen('external-ready', () => { setActive(true); externalSync(true); });
  externalEvents.listen('external-closed', () => { setActive(false); externalLast = ''; });
  externalEvents.listen('external-key', ({ payload }) => {
    if (!externalActive || document.querySelector('dialog[open]')) return;
    document.body.dispatchEvent(new KeyboardEvent('keydown', { ...payload, bubbles: true, cancelable: true }));
  });
  menu?.addEventListener('click', async () => {
    try {
      if (externalActive) { await window.__TAURI__.core.invoke('external_close'); return; }
      await window.__TAURI__.core.invoke('external_open');
      setActive(true);
      externalSync(true);
    } catch (error) {
      if (typeof toast === 'function') toast('Bildfönstret kunde inte öppnas: ' + error);
    }
  });
}
