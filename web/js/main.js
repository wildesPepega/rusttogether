import { brand, el } from './api.js';
import { routeFor } from './ui.js';

const base = new URL(document.baseURI);
const titles = { dashboard: 'rusttogether', room: 'Raum – rusttogether', admin: 'Admin · rusttogether' };
let page;
let curtain;
let scene = 0;
let shakaScript;

function loadPage(route) {
  if (route === 'dashboard') return import('./dashboard.js');
  if (route === 'admin') return import('./admin.js');
  // A direct room visit already includes the player. Load it once on a soft visit.
  if (!window.shaka && !shakaScript) {
    shakaScript = new Promise((resolve) => {
      const script = el('script', { src: 'static/vendor/shaka-player.dash.js', onload: resolve, onerror: resolve });
      document.head.append(script);
    });
  }
  return Promise.all([import('./room.js'), shakaScript]).then(([room]) => room);
}

const curtainTiming = { close: 450, hold: 250, open: 530 };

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
  const mark = cover.querySelector('.brand');
  if (opening) {
    mark.animate({ opacity: [1, 0] }, { duration: 145, fill: 'forwards' });
  } else {
    mark.animate({ opacity: [0, 1], transform: ['translateY(-.32em)', 'translateY(0)'] },
      { delay: timing.duration - 40, duration: 190, easing: 'ease-out', fill: 'both' });
  }
  return Promise.allSettled(panels);
}

// Browser back/forward can interrupt a transition. Only the latest one swaps views.
async function changeScene(swap, animate = true) {
  const turn = ++scene;
  curtain?.remove();
  if (!animate || matchMedia('(prefers-reduced-motion: reduce)').matches || !Element.prototype.animate) {
    return swap();
  }
  const panel = () => el('div', { class: 'curtain-panel' }, el('div', { class: 'curtain-edge' }));
  const cover = el('div', { class: 'curtain', 'aria-hidden': 'true' }, panel(), panel(), brand({ link: false }));
  curtain = cover;
  document.body.append(cover);
  try {
    await drawCurtain(cover, false);
    if (turn !== scene) return;
    // Let the mark settle while the new view loads, with a ceiling for slow connections.
    const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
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
    page?.abort();
    page = new AbortController();
    const { signal } = page;
    if (push && url.href !== location.href) history.pushState(null, '', url.href);
    const app = el('div', { id: 'app', class: route === 'room' ? '' : 'shell', tabindex: -1 },
      el('p', { class: 'muted center', role: 'status' }, 'Lädt…'));
    document.getElementById('app').replaceWith(app);
    document.getElementById('toasts').replaceChildren();
    document.body.className = route === 'room' ? 'page-room' : route === 'admin' ? 'page-dashboard page-admin' : 'page-dashboard';
    document.title = titles[route];
    window.scrollTo(0, 0);
    if (animate) app.focus({ preventScroll: true });
    const refresh = () => {
      if (!signal.aborted) navigate(new URL(location.href));
    };
    try {
      const { mount, error } = await loaded;
      if (error) throw error;
      if (!signal.aborted) await mount(app, { signal, refresh, changeScene });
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
