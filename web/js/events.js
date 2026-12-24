// The calendar of seasonal events, and whether one is on for this visitor: switched on by the admin
// (list in the page's meta tag), in season, and not switched off in this browser.
// An admin can try an event in one tab at any time.

const OFF_KEY = 'rt_events_off';
const TEST_KEY = 'rt_event_test';
/** A tried New Year is this far away once a room is open. */
const TEST_COUNTDOWN = 20_000;
const HOUR = 3_600_000;

/** Same ids as src/events.rs. */
export const EVENTS = [
  { id: 'advent', title: 'Advent', when: '1. bis 24. Dezember', text: 'Lichterkette an der Kopfleiste, jeden Tag leuchtet ein Lämpchen mehr.' },
  { id: 'snow', title: 'Schnee', when: '23. bis 25. Dezember', text: 'Es schneit, liegender Schnee lässt sich mit der Maus wegwischen.' },
  { id: 'newyear', title: 'Silvester', when: '31. Dezember und 1. Januar', text: 'Countdown im Raum ab 20 Uhr, um Mitternacht Feuerwerk. Deutsche Zeit, für alle gleichzeitig.' },
  { id: 'valentine', title: 'Valentinstag', when: '14. Februar', text: 'Reaktionen im Player steigen mit Herzen auf.' },
  { id: 'april', title: 'Aprilscherz', when: '1. April', text: 'Der Player hängt schief. Der erste Klick darauf rückt ihn gerade.' },
  { id: 'easter', title: 'Ostern', when: 'Karfreitag bis Ostermontag', text: '5 versteckte Eier. Wer alle findet, bekommt ein Ei neben den Namen.' },
  { id: 'halloween', title: 'Halloween', when: '29. bis 31. Oktober', text: 'Ab und zu fliegt eine Fledermaus vorbei.' },
];

/** Easter Sunday in the Gregorian calendar (anonymous algorithm), local midnight. */
export function easterSunday(year) {
  const a = year % 19;
  const b = Math.floor(year / 100);
  const c = year % 100;
  const h = (19 * a + b - Math.floor(b / 4) - Math.floor((b - Math.floor((b + 8) / 25) + 1) / 3) + 15) % 30;
  const l = (32 + 2 * (b % 4) + 2 * Math.floor(c / 4) - h - (c % 4)) % 7;
  const m = Math.floor((a + 11 * h + 22 * l) / 451);
  const n = h + l - 7 * m + 114;
  return new Date(year, Math.floor(n / 31) - 1, (n % 31) + 1);
}

/** The turn of the year in Germany that is closest to `date` (winter time: always 23:00 UTC). */
export function newYearMoment(date) {
  const year = date.getUTCFullYear() + (date.getUTCMonth() >= 6 ? 1 : 0);
  return Date.UTC(year, 0, 1) - HOUR;
}

/** In the visitor's own time zone, except New Year. */
export function inSeason(id, date = new Date()) {
  const month = date.getMonth() + 1;
  const day = date.getDate();
  switch (id) {
    case 'advent': return month === 12 && day <= 24;
    case 'snow': return month === 12 && day >= 23 && day <= 25;
    case 'newyear': return Math.abs(date - newYearMoment(date)) < 24 * HOUR;
    case 'valentine': return month === 2 && day === 14;
    case 'april': return month === 4 && day === 1;
    case 'easter': {
      const sunday = easterSunday(date.getFullYear());
      const at = new Date(date.getFullYear(), date.getMonth(), day);
      const days = Math.round((at - sunday) / (24 * HOUR));
      return days >= -2 && days <= 1;
    }
    case 'halloween': return month === 10 && day >= 29;
    default: return false;
  }
}

const meta = () => document.querySelector('meta[name="events"]');
const isEnabled = (id) => (meta()?.content || '').split(',').includes(id);

/** After a change on the admin page; other visitors get it with their next page load. */
export function setEnabledEvents(ids) {
  meta()?.setAttribute('content', ids.join(','));
  changed();
}

export const isOff = () => localStorage.getItem(OFF_KEY) === '1';

export function setOff(off) {
  localStorage.setItem(OFF_KEY, off ? '1' : '0');
  changed();
}

export const testedEvent = () => sessionStorage.getItem(TEST_KEY);

/** Tries an event in this tab only; null ends it. */
export function testEvent(id) {
  for (const key of [`${TEST_KEY}_at`, 'rt_april', 'rt_eggs_test']) sessionStorage.removeItem(key);
  if (id) sessionStorage.setItem(TEST_KEY, id);
  else sessionStorage.removeItem(TEST_KEY);
  changed();
}

/** Would it run now, if this visitor had not switched events off? */
const due = (id) => (testedEvent() ? testedEvent() === id : isEnabled(id) && inSeason(id, new Date(clock())));

export const eventOn = (id) => due(id) && (!!testedEvent() || !isOff());
export const anyEventDue = () => EVENTS.some((e) => due(e.id));

const listeners = new Set();
export const onEventsChange = (fn) => listeners.add(fn);
function changed() { for (const fn of listeners) fn(); }

let offset = 0;
/** Seconds the server's clock is ahead; rooms know it. */
export function setClockOffset(seconds) { offset = seconds * 1000; }
/** Milliseconds, the same in every browser of a room. */
export const clock = () => Date.now() + offset;

/** The midnight to count down to. While trying it out it comes soon after a room is open. */
export function midnight(inRoom) {
  if (testedEvent() !== 'newyear') return newYearMoment(new Date(clock()));
  const key = `${TEST_KEY}_at`;
  if (inRoom && !sessionStorage.getItem(key)) sessionStorage.setItem(key, String(clock() + TEST_COUNTDOWN));
  return Number(sessionStorage.getItem(key)) || Infinity;
}

/** What flies through the game on the "server unavailable" screen. */
export function gameLook() {
  if (eventOn('snow') || eventOn('advent')) return 'sleigh';
  if (eventOn('halloween')) return 'bat';
  if (eventOn('easter')) return 'egg';
  return null;
}
