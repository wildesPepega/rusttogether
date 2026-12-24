// Seasonal effects made of page elements: the New Year countdown, the April joke, the Easter eggs,
// and the switch in the footer.
import { el, toast } from './api.js';
import { icon } from './icons.js';
import { anyEventDue, clock, eventOn, isOff, midnight, onEventsChange, setOff, testedEvent } from './events.js';

const HOUR = 3_600_000;

/** The switch in the footer; hidden while no event is due (see initParty). */
export function eventSwitch() {
  const button = el('button', { class: 'footer-icon ghost footer-button event-switch', type: 'button', onclick: () => {
    setOff(!isOff());
    show();
  } }, icon('sparkle'));
  const show = () => {
    const label = isOff() ? 'Event-Effekte einschalten' : 'Event-Effekte ausschalten';
    button.title = label;
    button.setAttribute('aria-label', label);
    button.classList.toggle('off', isOff());
    button.classList.toggle('hidden', !anyEventDue());
  };
  show();
  return button;
}

// ---------- New Year ----------

/** Text of the countdown; '' when it is not shown. `left` in milliseconds. */
export function countdownText(left, year) {
  if (left <= 0 || left > 4 * HOUR) return '';
  const s = Math.ceil(left / 1000);
  const two = (n) => String(n).padStart(2, '0');
  const h = Math.floor(s / 3600);
  const time = h ? `${h}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
  return `Noch ${time} bis ${year}`;
}

/** Large text over the video: the last ten seconds, then the greeting. */
export function midnightText(left, year) {
  if (left > 0 && left <= 10_000) return String(Math.ceil(left / 1000));
  return left <= 0 && left > -7000 ? `Frohes neues Jahr ${year}!` : '';
}

function setText(parent, name, text) {
  let node = parent.querySelector(`:scope > .${name}`);
  if (!text) return node?.remove();
  if (!node) parent.append(node = el('div', { class: name, role: name === 'countdown' ? 'timer' : 'status' }));
  if (node.textContent !== text) node.textContent = text;
}

function countdown() {
  const now = document.querySelector('.stage .now');
  const player = document.querySelector('.stage .player');
  if (!now || !player) return;
  const on = eventOn('newyear');
  const at = on ? midnight(true) : 0;
  const left = on ? at - clock() : Infinity;
  // half a day later it is the new year everywhere
  const year = on ? new Date((testedEvent() ? clock() + 183 * 24 * HOUR : at + 12 * HOUR)).getUTCFullYear() : 0;
  setText(now, 'countdown', countdownText(left, year));
  setText(player, 'midnight', midnightText(left, year));
}

// ---------- 1 April ----------

const STRAIGHT = 'rt_april';
const tilted = () => document.body.classList.contains('april');

function april() {
  document.body.classList.toggle('april', eventOn('april') && !sessionStorage.getItem(STRAIGHT));
}

/** The first click on the crooked player straightens it and must not pause the room. */
function straighten() {
  let swallow = false;
  const on = (ev) => ev.target instanceof Element && ev.target.closest('.stage > .player');
  window.addEventListener('pointerdown', (ev) => {
    swallow = tilted() && !document.fullscreenElement && !!on(ev);
    if (!swallow) return;
    ev.stopPropagation();
    sessionStorage.setItem(STRAIGHT, '1');
    april();
    toast('April, April! Jetzt hängt er wieder gerade.');
  }, true);
  for (const type of ['pointerup', 'click', 'dblclick']) {
    window.addEventListener(type, (ev) => {
      // a click from the keyboard has no detail and is not the one to swallow
      if (!swallow || !on(ev) || (type === 'click' && !ev.detail)) return;
      ev.stopPropagation();
      if (type !== 'pointerup') ev.preventDefault();
    }, true);
  }
}

// ---------- Easter ----------

/** Where the eggs lie; each is found once per year. */
const NESTS = [
  ['start', '.join-stack > .note'],
  ['now', '.stage .now'],
  ['history', '[data-panel="history"]'],
  ['members', '[data-panel="members"]'],
  ['privacy', 'dialog.privacy'],
];

/** Eggs found this year, from the stored text. */
export function foundEggs(stored, year) {
  try {
    const v = JSON.parse(stored);
    return v.year === year ? NESTS.map(([id]) => id).filter((id) => v.found.includes(id)) : [];
  } catch { return []; }
}

const eggStore = () => (testedEvent() ? [sessionStorage, 'rt_eggs_test'] : [localStorage, 'rt_eggs']);
const eggs = () => { const [store, key] = eggStore(); return foundEggs(store.getItem(key), new Date().getFullYear()); };
/** Tells the room, which shows the egg next to the name. */
export const allEggsFound = () => eventOn('easter') && eggs().length === NESTS.length;

function take(id, node) {
  const [store, key] = eggStore();
  const found = [...new Set([...eggs(), id])];
  store.setItem(key, JSON.stringify({ year: new Date().getFullYear(), found }));
  node.remove();
  if (found.length < NESTS.length) {
    return toast(`Ei ${found.length} von ${NESTS.length} gefunden! Die anderen liegen auf der Startseite, im Raum und wo man selten hinschaut.`);
  }
  toast('Alle Ostereier gefunden! Im Raum steht jetzt ein Ei neben deinem Namen.');
  document.dispatchEvent(new CustomEvent('rt-eggs'));
}

function hideEggs() {
  const found = eventOn('easter') ? eggs() : null;
  for (const [id, where] of NESTS) {
    const nest = document.querySelector(where);
    const egg = nest?.querySelector(':scope > .egg');
    if (!found || found.includes(id)) egg?.remove();
    else if (nest && !egg) {
      const node = el('button', { class: 'egg', type: 'button', title: 'Ein Osterei!', 'aria-label': 'Osterei', onclick: () => take(id, node) });
      nest.append(node);
    }
  }
}

// ---------- Valentine's Day ----------

/** Hearts that rise with a reaction. */
export function hearts() {
  return eventOn('valentine') ? [0, 1, 2].map((i) => el('i', { class: `heart heart-${i}` }, '♥')) : [];
}

export function initParty() {
  const update = () => {
    countdown();
    april();
    hideEggs();
    for (const b of document.querySelectorAll('.event-switch')) b.classList.toggle('hidden', !anyEventDue());
  };
  straighten();
  update();
  onEventsChange(update);
  setInterval(update, 250);
}
