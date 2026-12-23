// Small helpers shared by the pages. All URLs are relative to <base href>.

import { icon } from './icons.js';
import { guestAvatar, brandParts } from './ui.js';

const reducedMotion = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;

/** Plays the element's leave animation (class `leaving`), then calls `done`. */
export function leave(node, done) {
  if (reducedMotion() || !node.isConnected) { done(); return; }
  let finished = false;
  const finish = (event) => {
    if (finished || (event && (event.target !== node || event.animationName !== 'depart'))) return;
    finished = true;
    node.removeEventListener('animationend', finish);
    done();
  };
  node.classList.add('leaving');
  node.addEventListener('animationend', finish);
  setTimeout(finish, 400);
}

/** Closes a dialog with its leave animation. */
export function closeDialog(d) {
  if (!d.open || d.classList.contains('leaving')) return;
  leave(d, () => { d.classList.remove('leaving'); d.close(); });
}

/** Dialogs animate out on Escape as well. */
export function animateEscape(d) {
  d.addEventListener('cancel', (e) => { e.preventDefault(); closeDialog(d); });
  return d;
}

/** Profile picture: the Discord avatar, else (or when it fails to load) a generated face. */
export function avatar(person, cls = '') {
  const fallback = guestAvatar(person.name || person.id || '?');
  const img = el('img', { class: `avatar ${cls}`.trim(), src: person.avatar || fallback, alt: '' });
  if (person.avatar) img.addEventListener('error', () => { img.src = fallback; }, { once: true });
  return img;
}

export async function api(path, { method = 'GET', body, signal } = {}) {
  const opts = { method, credentials: 'same-origin', headers: {}, signal };
  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  const resp = await fetch(path, opts);
  let data = null;
  const text = await resp.text();
  if (text) {
    try { data = JSON.parse(text); } catch { data = null; }
  }
  if (!resp.ok) {
    const err = new Error((data && data.error) || `Fehler ${resp.status}`);
    err.status = resp.status;
    throw err;
  }
  return data;
}

/** Creates an element: el('button', {class: 'x', onclick: f}, 'Text', child). Text is always textContent. */
export function el(tag, attrs = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k === 'dataset') Object.assign(e.dataset, v);
    else if (k.startsWith('on') && typeof v === 'function') e.addEventListener(k.slice(2), v);
    else if (k === 'text') e.textContent = v;
    else if (v === true) e.setAttribute(k, '');
    else e.setAttribute(k, String(v));
  }
  for (const c of children.flat()) {
    if (c === undefined || c === null || c === false) continue;
    e.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return e;
}

export function clear(node) {
  while (node.firstChild) node.firstChild.remove();
  return node;
}

export async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = el('textarea', { class: 'offscreen' });
    ta.value = text;
    document.body.append(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch { ok = false; }
    ta.remove();
    return ok;
  }
}

export function toast(message, { actionLabel, onAction, timeout = 5000, kind = 'info' } = {}) {
  const box = document.querySelector('.admin-modal[open] .admin-toasts') || document.getElementById('toasts') || document.body.appendChild(el('div', { id: 'toasts' }));
  const t = el('div', { class: `toast toast-${kind}`, role: 'status' }, el('span', { text: message }));
  if (actionLabel) {
    t.append(el('button', {
      class: 'link',
      onclick: () => { onAction(); leave(t, () => t.remove()); },
    }, actionLabel));
  }
  box.append(t);
  setTimeout(() => leave(t, () => t.remove()), timeout);
  return t;
}

/**
 * A question in our own dialog instead of the browser's confirm(). Resolves true only for the
 * confirm button; Escape, the cancel button and a click beside the box all mean no. The cancel
 * button has the focus, so a stray Enter does not delete anything.
 */
export function confirmDialog({ title, text, confirm = 'OK', danger = false, iconName = null }) {
  return new Promise((resolve) => {
    let answer = false;
    const yes = el('button', { class: danger ? 'danger' : 'primary', onclick: () => { if (!d.classList.contains('leaving')) { answer = true; closeDialog(d); } } },
      ...(iconName ? [icon(iconName)] : []), confirm);
    const no = el('button', { class: 'ghost', onclick: () => closeDialog(d) }, 'Abbrechen');
    const d = el('dialog', { class: 'confirm', 'aria-labelledby': 'confirm-title' },
      el('h2', { id: 'confirm-title' }, title),
      ...(text ? [el('p', {}, text)] : []),
      el('div', { class: 'row end' }, no, yes));
    d.addEventListener('click', (e) => { if (e.target === d) closeDialog(d); });
    d.addEventListener('close', () => { d.remove(); resolve(answer); });
    animateEscape(d);
    document.body.append(d);
    d.showModal();
    no.focus();
  });
}

/** The header links home. The same mark on the curtain is purely decorative. */
/** The name of this site (admin setting), "rusttogether" unless the admin chose another. */
export function appName() {
  return document.querySelector('meta[name="app-name"]')?.content || 'rusttogether';
}

export function appVersion() {
  return document.querySelector('meta[name="app-version"]')?.content || '';
}

function brandName() {
  const [a, b] = brandParts(appName());
  return el('span', { class: 'brand-name' }, el('span', { class: 'a' }, a), el('span', { class: 'b' }, b));
}

export function brand({ link = true } = {}) {
  return el(link ? 'a' : 'span', { class: 'brand', href: link ? './' : null }, brandName(), el('span', { class: 'sticker' }, 'Kino'));
}

/** After the admin renamed the site: update the logo and title without a reload. */
export function setAppName(name) {
  const old = appName();
  document.querySelector('meta[name="app-name"]')?.setAttribute('content', name || 'rusttogether');
  for (const b of document.querySelectorAll('.brand-name')) b.replaceWith(brandName());
  for (const n of document.querySelectorAll('.app-name')) n.textContent = appName();
  document.title = document.title.replace(old, appName());
}
