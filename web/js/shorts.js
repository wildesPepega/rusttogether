// Shorts for the whole room: the bar below the player and the gestures on it.
import { el, clear } from './api.js';
import { icon } from './icons.js';

const TOPICS = ['#shorts', '#funny', '#cats', '#memes', '#gaming', '#satisfying', '#food'];

/** Turns wheel events into single steps: a trackpad keeps sending them long after the fingers are gone. */
export class WheelSteps {
  constructor() {
    this.sum = 0;
    this.last = -Infinity;
    this.used = false;
  }

  /** 1 for the next one, -1 for the previous one, 0 for neither. */
  step(deltaY, now) {
    if (now - this.last > 180) {
      this.sum = 0;
      this.used = false;
    }
    this.last = now;
    if (this.used) return 0;
    this.sum += deltaY;
    if (Math.abs(this.sum) < 40) return 0;
    this.used = true;
    return Math.sign(this.sum);
  }
}

/** 1 for a swipe up (next), -1 for one down, 0 for taps and sideways moves. */
export function swipeStep(dx, dy) {
  if (Math.abs(dy) < 50 || Math.abs(dy) < Math.abs(dx) * 1.5) return 0;
  return dy < 0 ? 1 : -1;
}

/** `step(back)` is called for every gesture on the player while `active()`. */
export function bindGestures(player, { active, step }) {
  const wheel = new WheelSteps();
  const inMenu = (target) => target.closest('.menu');
  player.root.addEventListener('wheel', (ev) => {
    if (!active() || ev.ctrlKey || inMenu(ev.target)) return;
    ev.preventDefault();
    const dir = wheel.step(ev.deltaY * (ev.deltaMode === WheelEvent.DOM_DELTA_LINE ? 30 : 1), ev.timeStamp);
    if (dir) step(dir < 0);
  }, { passive: false });
  let start = null;
  player.root.addEventListener('pointerdown', (ev) => {
    start = active() && ev.pointerType !== 'mouse' && ev.isPrimary && !ev.target.closest('.menu, .controls')
      ? { id: ev.pointerId, x: ev.clientX, y: ev.clientY } : null;
  });
  player.root.addEventListener('pointerup', (ev) => {
    if (!start || ev.pointerId !== start.id) return;
    const dir = swipeStep(ev.clientX - start.x, ev.clientY - start.y);
    start = null;
    if (dir && active()) step(dir < 0);
  });
  player.root.addEventListener('pointercancel', () => { start = null; });
}

export function shortsBar({ start, step, end }) {
  const root = el('div', { class: 'shorts-bar' });
  let shown;

  const topicForm = (topic) => {
    const input = el('input', {
      name: 'topic', list: 'shorts-topics', maxlength: 100, autocomplete: 'off', spellcheck: false,
      value: topic, 'aria-label': 'Thema oder Kanal', placeholder: '#thema oder @kanal',
    });
    // otherwise the browser offers only suggestions that match the current topic
    input.addEventListener('focus', () => input.select());
    const form = el('form', { class: 'shorts-topic' }, input,
      el('datalist', { id: 'shorts-topics' }, TOPICS.map((t) => el('option', { value: t }))),
      el('button', { type: 'submit' }, 'Wechseln'));
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      input.blur();
      start(input.value.trim());
    });
    return form;
  };

  return {
    root,
    render(shorts) {
      const key = JSON.stringify([shorts?.topic, shorts?.loading]);
      if (key !== shown) {
        shown = key;
        if (!shorts) {
          clear(root).append(el('button', { onclick: () => start('') }, icon('shorts'), 'Shorts zusammen schauen'));
        } else if (!shorts.topic) {
          clear(root).append(el('span', { class: 'row', role: 'status' }, el('span', { class: 'spinner' }), 'Shorts werden geladen…'),
            el('button', { class: 'ghost small', onclick: end }, icon('close'), 'Abbrechen'));
        } else {
          clear(root).append(
            el('button', { class: 'round', title: 'Vorheriger Short (Pfeil hoch)', 'aria-label': 'Vorheriger Short', dataset: { back: '' }, onclick: () => step(true) }, icon('up')),
            el('button', { class: 'round primary', title: 'Nächster Short (Pfeil runter)', 'aria-label': 'Nächster Short', disabled: shorts.loading, onclick: () => step(false) },
              shorts.loading ? el('span', { class: 'spinner' }) : icon('down')),
            topicForm(shorts.topic),
            el('button', { class: 'ghost', onclick: end }, icon('close'), 'Beenden'));
        }
      }
      const back = root.querySelector('[data-back]');
      if (back) back.disabled = !shorts.back;
    },
  };
}
