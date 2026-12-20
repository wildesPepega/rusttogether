import { el } from './api.js';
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

function drawCurtain(node, opening) {
  return Promise.all([...node.children].map((panel, i) => {
    const off = { transform: `translateX(${i ? 102 : -102}%)` };
    const closed = { transform: 'translateX(0)' };
    return panel.animate(opening ? [closed, off] : [off, closed], {
      duration: opening ? 340 : 225, easing: 'cubic-bezier(.45,0,.2,1)', fill: 'forwards',
    }).finished.catch(() => {});
  }));
}

// Browser back/forward can interrupt a transition. Only the latest one swaps views.
async function changeScene(swap, animate = true) {
  const turn = ++scene;
  curtain?.remove();
  if (!animate || matchMedia('(prefers-reduced-motion: reduce)').matches || !Element.prototype.animate) {
    return swap();
  }
  const cover = el('div', { class: 'curtain', 'aria-hidden': 'true' }, el('div'), el('div'));
  curtain = cover;
  document.body.append(cover);
  try {
    await drawCurtain(cover, false);
    if (turn !== scene) return;
    // A slow connection must not keep the curtain closed over the loading message.
    await Promise.race([swap(), new Promise((resolve) => setTimeout(resolve, 900))]);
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
