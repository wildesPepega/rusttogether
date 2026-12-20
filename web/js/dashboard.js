import { api, el, clear, copyText, toast, brand, confirmDialog, avatar, leave } from './api.js';
import { icon } from './icons.js';

const NOTE_COLORS = ['mint', 'peach', 'rose', 'green'];

function header(me, refresh) {
  return el('header', { class: 'topbar' },
    brand(),
    me && me.logged_in
      ? el('div', { class: 'user' },
        avatar(me),
        el('span', { text: me.name }),
        me.admin ? el('a', { class: 'button small accent', href: 'admin' }, icon('shield'), 'Admin') : null,
        el('button', { class: 'small', onclick: () => logout(refresh), title: 'Abmelden' }, icon('logout'), 'Abmelden'))
      : null);
}

async function logout(refresh) {
  try {
    await api('auth/logout', { method: 'POST' });
  } catch (e) {
    toast(e.message, { kind: 'error' });
    return;
  }
  refresh();
}

function note(color, tilt, ...children) {
  return el('section', { class: `note ${color} ${tilt}` }, el('span', { class: 'pin' }), ...children);
}

function intro(title, text) {
  return el('div', { class: 'intro' }, el('h1', {}, title), el('p', {}, text));
}

function loginView() {
  return [
    intro('Was schauen wir heute?',
      'YouTube zusammen schauen – synchron, ohne Werbung und mit SponsorBlock. Zum Mitschauen brauchst du nur einen Einladungslink.'),
    el('div', { class: 'stack' },
      note('green', 'tilt-l',
        el('span', { class: 'doodle' }, icon('popcorn')),
        el('h2', {}, 'WatchMaster-Login'),
        el('p', {},
          'Dieser Login ist nur für WatchMaster – also für Leute, die Räume erstellen dürfen. '
          + 'Zum Zuschauen brauchst du ihn nicht: Öffne einfach den Einladungslink, den du bekommen hast.'),
        el('p', { class: 'small muted' }, 'Für die Anmeldung speichern wir deine Discord-ID, deinen Anzeigenamen, dein Profilbild und die Sitzungsdaten.'),
        el('a', { class: 'button primary big wide', href: 'auth/login' }, icon('discord'), 'Mit Discord anmelden'))),
  ];
}

function noPermissionView(me) {
  return [
    intro(`Hey ${me.name}!`, 'Schön, dass du da bist.'),
    el('div', { class: 'stack' },
      note('rose', 'tilt-r',
        el('span', { class: 'doodle' }, icon('lock')),
        el('h2', {}, 'Du bist kein WatchMaster'),
        el('p', {},
          'Dein Discord-Konto darf keine Räume erstellen. Frag die Person, die diesen Server betreibt. '
          + 'Über einen Einladungslink kannst du trotzdem jedem Raum beitreten.'))),
  ];
}

function linkRow(room) {
  const link = el('input', { class: 'link-field', readonly: true, value: room.invite_url, 'aria-label': 'Einladungslink' });
  link.addEventListener('focus', () => link.select());
  return el('div', { class: 'room-link' },
    link,
    el('button', {
      class: 'round', title: 'Link kopieren', 'aria-label': 'Link kopieren',
      onclick: async () => toast(await copyText(room.invite_url) ? 'Link kopiert' : 'Kopieren fehlgeschlagen'),
    }, icon('copy')));
}

function roomHead(room, ...extra) {
  return el('div', { class: 'room-head' },
    el('a', { class: 'room-name', href: room.invite_url, text: room.name }),
    el('span', { class: 'spacer' }),
    ...extra,
    el('span', { class: room.online > 0 ? 'badge live' : 'badge' }, icon('users'), `${room.online} online`));
}

function sharedSwitch(room, reload) {
  const cb = el('input', { type: 'checkbox', checked: room.shared });
  cb.addEventListener('change', async () => {
    cb.disabled = true;
    try {
      await api(`api/rooms/${room.id}`, { method: 'PATCH', body: { shared: cb.checked } });
      toast(cb.checked ? 'Andere WatchMaster sehen den Raum jetzt' : 'Der Raum ist wieder nur für dich sichtbar');
      reload();
    } catch (e) {
      cb.checked = !cb.checked;
      toast(e.message, { kind: 'error' });
    } finally {
      cb.disabled = false;
    }
  });
  return el('label', { class: 'check' }, cb, 'Für alle WatchMaster sichtbar');
}

function roomNote(room, i, reload) {
  const item = el('li', { class: `note room ${NOTE_COLORS[i % NOTE_COLORS.length]} ${i % 2 ? 'tilt-r' : 'tilt-l'}` },
    el('span', { class: 'pin' }),
    roomHead(room, room.shared ? el('span', { class: 'badge', title: 'Für alle WatchMaster sichtbar' }, icon('eye'), 'geteilt') : null),
    linkRow(room),
    sharedSwitch(room, reload),
    el('div', { class: 'room-actions' },
      el('a', { class: 'button primary small', href: room.invite_url }, icon('door'), 'Öffnen'),
      el('button', {
        class: 'small',
        onclick: async () => {
          const ok = await confirmDialog({
            title: `Neuen Link für „${room.name}“?`,
            text: 'Der alte Link funktioniert dann nicht mehr. Wer gerade im Raum ist, bleibt drin und bekommt den neuen Link.',
            confirm: 'Link erneuern',
            iconName: 'link',
            danger: true,
          });
          if (!ok) return;
          try {
            await api(`api/rooms/${room.id}/invite`, { method: 'POST' });
            toast('Neuer Link erzeugt');
            reload();
          } catch (e) { toast(e.message, { kind: 'error' }); }
        },
      }, icon('link'), 'Link erneuern'),
      el('button', {
        class: 'small danger',
        onclick: async () => {
          const ok = await confirmDialog({
            title: `Raum „${room.name}“ löschen?`,
            text: 'Warteschlange und Verlauf gehen verloren, der Link funktioniert nicht mehr. Das lässt sich nicht rückgängig machen.',
            confirm: 'Löschen',
            iconName: 'trash',
            danger: true,
          });
          if (!ok) return;
          try {
            await api(`api/rooms/${room.id}`, { method: 'DELETE' });
            leave(item, reload);
          } catch (e) { toast(e.message, { kind: 'error' }); }
        },
      }, icon('trash'), 'Löschen')));
  return item;
}

/** A room another WatchMaster shares: join and pass the link on, nothing to manage. */
function sharedNote(room, i) {
  return el('li', { class: `note room ${NOTE_COLORS[(i + 2) % NOTE_COLORS.length]} ${i % 2 ? 'tilt-l' : 'tilt-r'}` },
    el('span', { class: 'pin' }),
    roomHead(room),
    el('p', { class: 'muted small owner-line' }, icon('crown'), `von ${room.owner || 'einem anderen WatchMaster'}`),
    linkRow(room),
    el('div', { class: 'room-actions' },
      el('a', { class: 'button primary small', href: room.invite_url }, icon('door'), 'Beitreten')));
}

async function roomsView(me, signal) {
  const list = el('ul', { class: 'rooms' });
  const sharedList = el('ul', { class: 'rooms' });
  const sharedBox = el('div', { class: 'hidden' }, el('h2', {}, 'Räume anderer WatchMaster'), sharedList);
  let previous = new Set();
  const reload = async () => {
    try {
      const rooms = await api('api/rooms');
      const mine = rooms.filter((r) => r.mine);
      const others = rooms.filter((r) => !r.mine);
      const append = (target, room, item) => {
        if (!previous.has(room.id)) item.classList.add('enter');
        target.append(item);
      };
      clear(list);
      if (!mine.length) list.append(el('li', { class: 'muted center' }, 'Noch keine Räume – leg oben einen an.'));
      mine.forEach((r, i) => append(list, r, roomNote(r, i, reload)));
      clear(sharedList);
      others.forEach((r, i) => append(sharedList, r, sharedNote(r, i)));
      previous = new Set(rooms.map((r) => r.id));
      sharedBox.classList.toggle('hidden', !others.length);
    } catch (e) {
      toast(e.message, { kind: 'error' });
    }
  };
  const name = el('input', { name: 'name', maxlength: 60, placeholder: 'z. B. Filmabend', required: true, 'aria-label': 'Name des Raums' });
  const form = el('form', { class: 'create' }, name, el('button', { class: 'primary', type: 'submit' }, icon('plus'), 'Erstellen'));
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      await api('api/rooms', { method: 'POST', body: { name: name.value } });
      name.value = '';
      reload();
    } catch (e) { toast(e.message, { kind: 'error' }); }
  });
  await reload();
  if (!signal.aborted) {
    const timer = setInterval(reload, 30000);
    signal.addEventListener('abort', () => clearInterval(timer), { once: true });
  }
  return [
    intro(`Hey ${me.name}!`, 'Du bist WatchMaster. Leg einen Raum an und schick den Link an deine Leute.'),
    el('div', { class: 'stack' },
      note('peach', 'tilt-r',
        el('span', { class: 'doodle' }, icon('film')),
        el('h2', {}, 'Neuer Raum'), form,
        me.room_idle_days ? el('p', { class: 'small muted' },
          `Nach ${me.room_idle_days} ${me.room_idle_days === 1 ? 'Tag' : 'Tagen'} ohne Besuch wird ein Raum automatisch gelöscht.`) : null),
      el('div', {}, el('h2', {}, 'Deine Räume'), list),
      sharedBox),
  ];
}

function footer() {
  return el('footer', { class: 'footer' },
    el('p', {}, 'rusttogether · YouTube zusammen schauen'),
    el('span', { class: 'sticker' }, 'BETA'));
}

export async function mount(app, { signal, refresh }) {
  let me;
  try {
    me = await api('api/me');
  } catch (e) {
    clear(app).append(el('p', { class: 'error center' }, `Server nicht erreichbar: ${e.message}`));
    return;
  }
  if (signal.aborted) return;
  const parts = [header(me, refresh)];
  if (!me.logged_in) parts.push(...loginView());
  else if (!me.can_create) parts.push(...noPermissionView(me));
  else parts.push(...await roomsView(me, signal));
  parts.push(footer());
  clear(app).append(...parts);
}
