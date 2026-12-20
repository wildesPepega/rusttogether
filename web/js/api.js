// Small helpers shared by the pages. All URLs are relative to <base href>.

import { icon } from './icons.js';

export async function api(path, { method = 'GET', body } = {}) {
  const opts = { method, credentials: 'same-origin', headers: {} };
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
  const box = document.getElementById('toasts') || document.body.appendChild(el('div', { id: 'toasts' }));
  const t = el('div', { class: `toast toast-${kind}`, role: 'status' }, el('span', { text: message }));
  if (actionLabel) {
    t.append(el('button', {
      class: 'link',
      onclick: () => { onAction(); t.remove(); },
    }, actionLabel));
  }
  box.append(t);
  setTimeout(() => t.remove(), timeout);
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
    const yes = el('button', { class: danger ? 'danger' : 'primary', onclick: () => { answer = true; d.close(); } },
      ...(iconName ? [icon(iconName)] : []), confirm);
    const no = el('button', { class: 'ghost', onclick: () => d.close() }, 'Abbrechen');
    const d = el('dialog', { class: 'confirm', 'aria-labelledby': 'confirm-title' },
      el('h2', { id: 'confirm-title' }, title),
      ...(text ? [el('p', {}, text)] : []),
      el('div', { class: 'row end' }, no, yes));
    d.addEventListener('click', (e) => { if (e.target === d) d.close(); });
    d.addEventListener('close', () => { d.remove(); resolve(answer); });
    document.body.append(d);
    d.showModal();
    no.focus();
  });
}

/** The wordmark in the header. */
export function brand() {
  return el('a', { class: 'brand', href: './' },
    el('span', {}, el('span', { class: 'a' }, 'rust'), el('span', { class: 'b' }, 'together')),
    el('span', { class: 'sticker' }, 'Kino'));
}

export function initials(name) {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  const s = parts.length > 1 ? parts[0][0] + parts[1][0] : (parts[0] || '?').slice(0, 2);
  return s.toUpperCase();
}
