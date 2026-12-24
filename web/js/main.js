import { appName, brand, el } from './api.js';
import { lightButtons } from './buttons.js';
import { monitorServer } from './connection.js';
import { flappy } from './flappy.js';
import { icon } from './icons.js';
import { gameLook } from './events.js';
import { initParty } from './party.js';
import { initScenery } from './scenery.js';
import { routeFor } from './ui.js';

const base = new URL(document.baseURI);
const titles = { dashboard: '', room: 'Raum – ', admin: 'Admin · ', setup: 'Einrichtung · ' };
let page;
let curtain;
let scene = 0;
let shakaScript;

function loadPage(route) {
  if (route === 'dashboard') return import('./dashboard.js');
  if (route === 'admin') return import('./admin.js');
  if (route === 'setup') return import('./setup.js');
  // A direct room visit already includes the player. Load it once on a soft visit.
  if (!window.shaka && !shakaScript) {
    shakaScript = new Promise((resolve) => {
      const script = el('script', { src: new URL('../vendor/shaka-player.dash.js', import.meta.url).href, onload: resolve, onerror: resolve });
      document.head.append(script);
    });
  }
  return Promise.all([import('./room.js'), shakaScript]).then(([room]) => room);
}

const curtainTiming = { close: 450, hold: 250, open: 530 };
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const motion = () => !matchMedia('(prefers-reduced-motion: reduce)').matches && Element.prototype.animate;
const panel = () => el('div', { class: 'curtain-panel' }, el('div', { class: 'curtain-edge' }));

function drawCurtain(cover, opening) {
  const timing = {
    duration: opening ? curtainTiming.open : curtainTiming.close,
    delay: opening ? 100 : 0, direction: opening ? 'reverse' : 'normal',
    easing: 'cubic-bezier(.37,0,.63,1)', fill: 'both',
  };
  // Reveal the stripes in place, so they don't rush past on wide screens.
  const panels = [...cover.querySelectorAll('.curtain-panel')].map((panel, i) => {
    const inset = (x) => i ? `inset(0 0 0 ${x})` : `inset(0 ${x} 0 0)`;
    panel.firstElementChild.animate([
      { transform: 'translateX(0)', opacity: 1 },
      { opacity: 1, offset: .78 },
      { transform: `translateX(${i ? '-' : ''}50%)`, opacity: 0 },
    ], timing);
    return panel.animate({ clipPath: [inset('100%'), inset('calc(50% - 1px)')] }, timing).finished;
  });
  const mark = cover.lastElementChild;
  if (opening) {
    mark.animate({ opacity: [1, 0] }, { duration: 145, fill: 'forwards' });
  } else {
    mark.animate({ opacity: [0, 1], transform: ['translateY(-.32em)', 'translateY(0)'] },
      { delay: timing.duration - 40, duration: 190, easing: 'ease-out', fill: 'both' });
  }
  return Promise.allSettled(panels);
}

// Keep the current view mounted behind the closed curtain, including any
// open dialogs. A modal also blocks room shortcuts and restores input focus.
function outageScreen(signal) {
  let cover;
  let closed;
  let game;
  function remove() {
    game?.stop();
    game = null;
    cover?.close();
    cover?.remove();
    cover = null;
  }
  signal.addEventListener('abort', remove, { once: true });
  return async (unavailable) => {
    if (unavailable) {
      remove();
      game = flappy(gameLook());
      cover = el('dialog', { class: 'curtain outage', closedby: 'none', 'aria-labelledby': 'outage-title',
        onkeydown: (event) => { if (event.key === 'Escape') event.preventDefault(); },
        oncancel: (event) => event.preventDefault() },
        panel(), panel(),
        el('div', { class: 'outage-content center' },
          brand({ link: false }),
          el('section', { class: 'note mint tilt-l' },
            el('span', { class: 'doodle' }, icon('offline')),
            el('h1', { id: 'outage-title' }, 'Server ist zurzeit nicht verfügbar'),
            el('p', {}, 'Sobald der Server wieder da ist, geht es hier automatisch weiter.'),
            el('span', { class: 'badge', role: 'status' }, icon('spinner', 'spin'), 'Verbinde erneut…'),
            game.node)));
      document.body.append(cover);
      cover.showModal();
      closed = motion() ? Promise.all([drawCurtain(cover, false), wait(1200)]) : Promise.resolve();
    } else {
      const current = cover;
      await closed;
      if (current !== cover || !cover) return;
      game?.stop();
      if (motion()) await drawCurtain(cover, true);
      if (current === cover) remove();
    }
  };
}

// Browser back/forward can interrupt a transition. Only the latest one swaps views.
async function changeScene(swap, animate = true) {
  const turn = ++scene;
  curtain?.remove();
  const fade = page?.beforeLeave?.(curtainTiming.close);
  if (!animate || !motion()) {
    if (fade) await fade;
    if (turn === scene) return swap();
    return;
  }
  const cover = el('div', { class: 'curtain', 'aria-hidden': 'true' }, panel(), panel(), brand({ link: false }));
  curtain = cover;
  document.body.append(cover);
  try {
    await Promise.all([drawCurtain(cover, false), fade]);
    if (turn !== scene) return;
    // Let the mark settle while the new view loads, with a ceiling for slow connections.
    await Promise.all([wait(curtainTiming.hold), Promise.race([swap(), wait(900)])]);
    if (turn === scene) await drawCurtain(cover, true);
  } finally {
    cover.remove();
    if (curtain === cover) curtain = null;
  }
}

function navigate(url, { push = false, animate = true } = {}) {
  const route = routeFor(url, base);
  if (!route) {
    document.getElementById('app').replaceChildren(el('a', { href: './' }, 'Zur Startseite'));
    return;
  }
  // Start loading during the close animation. The switch can be superseded before it finishes.
  const loaded = loadPage(route).catch((error) => ({ error }));
  return changeScene(async () => {
    for (const dialog of document.querySelectorAll('dialog[open]')) dialog.close();
    page?.controller.abort();
    page = { controller: new AbortController() };
    const { signal } = page.controller;
    const onLeave = (fn) => { if (!signal.aborted) page.beforeLeave = fn; };
    const connection = monitorServer(signal, outageScreen(signal));
    if (push && url.href !== location.href) history.pushState(null, '', url.href);
    const app = el('div', { id: 'app', class: route === 'room' ? '' : 'shell', tabindex: -1 },
      el('p', { class: 'muted center', role: 'status' }, 'Lädt…'));
    document.getElementById('app').replaceWith(app);
    document.getElementById('toasts').replaceChildren();
    document.body.className = route === 'room' ? 'page-room' : route === 'dashboard' ? 'page-dashboard' : `page-dashboard page-${route}`;
    document.title = titles[route] + appName();
    window.scrollTo(0, 0);
    if (animate) app.focus({ preventScroll: true });
    const refresh = () => {
      if (!signal.aborted) navigate(new URL(location.href));
    };
    try {
      const { mount, error } = await loaded;
      if (error) throw error;
      if (!signal.aborted) await mount(app, { signal, refresh, changeScene, connection, onLeave });
    } catch (error) {
      if (signal.aborted) return;
      console.error(error);
      app.replaceChildren(el('p', { class: 'error center' }, 'Seite konnte nicht geladen werden. ',
        el('a', { href: './' }, 'Zur Startseite')));
    }
  }, animate);
}

document.addEventListener('click', (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const link = event.target.closest('a[href]');
  if (!link || link.target || link.hasAttribute('download')) return;
  const url = new URL(link.href);
  if (url.hash || !routeFor(url, base)) return;
  event.preventDefault();
  if (url.href !== location.href) navigate(url, { push: true });
});
window.addEventListener('popstate', () => navigate(new URL(location.href)));
navigate(new URL(location.href), { animate: false });
initScenery();
initParty();
lightButtons().catch((error) => console.warn('3D-Schaltflächen nicht verfügbar', error));
