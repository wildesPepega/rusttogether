import { api, el, clear, copyText, toast, brand, confirmDialog, avatar, leave } from './api.js';
import { icon } from './icons.js';
import { footer } from './footer.js';
import { keepInputs } from './ui.js';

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
  return el('section', { class: `note ${color} ${tilt}` }, ...children);
}

function intro(title, text) {
  return el('div', { class: 'intro' }, el('h1', {}, title), el('p', {}, text));
}

/** After a login that was turned away; the id helps the admin to add the account. */
function deniedNote() {
  const id = new URLSearchParams(location.search).get('login_denied');
  if (id === null) return null;
  history.replaceState(history.state, '', location.pathname);
  return el('div', { class: 'stack', role: 'alert' }, note('rose', 'tilt-r',
    el('span', { class: 'doodle' }, icon('lock')),
    el('h2', {}, 'Anmeldung nicht möglich'),
    el('p', {}, 'Dein Discord-Konto ist kein WatchMaster, deshalb wurdest du nicht angemeldet. '
      + 'Zum Mitschauen brauchst du kein Konto: Der Joincode oder Einladungslink reicht.'),
    /^\d{1,20}$/.test(id) ? el('p', { class: 'small muted' }, `Du solltest WatchMaster sein? Gib dem Admin deine Discord-ID: ${id}`) : null));
}

function loginView(me) {
  const anyone = me.room_creation === 'discord';
  return [
    el('div', { class: 'stack' },
      note('green', 'tilt-l',
        el('span', { class: 'doodle' }, icon('popcorn')),
        el('h2', {}, anyone ? 'Räume erstellen' : 'WatchMaster-Login'),
        el('p', {}, anyone
          ? 'Melde dich mit Discord an, dann kannst du eigene Räume erstellen. Zum Zuschauen brauchst du kein Konto.'
          : 'Dieser Login ist nur für WatchMaster – also für Leute, die Räume erstellen dürfen. '
            + 'Zum Zuschauen brauchst du ihn nicht: Gib oben den Joincode ein oder öffne den Einladungslink, den du bekommen hast.'),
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
  const link = el('input', { class: 'link-field', readonly: true, value: room.invite_url, 'aria-label': 'Einladungslink', dataset: { keep: `link-${room.id}` } });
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

function listedSwitch(room, reload) {
  const cb = el('input', { type: 'checkbox', checked: room.listed });
  cb.addEventListener('change', async () => {
    cb.disabled = true;
    try {
      await api(`api/rooms/${room.id}`, { method: 'PATCH', body: { listed: cb.checked } });
      toast(cb.checked ? 'Der Raum steht jetzt in der öffentlichen Liste' : 'Der Raum ist nicht mehr öffentlich gelistet');
      reload();
    } catch (e) {
      cb.checked = !cb.checked;
      toast(e.message, { kind: 'error' });
    } finally {
      cb.disabled = false;
    }
  });
  return el('label', { class: 'check' }, cb, 'In der öffentlichen Raumliste zeigen');
}

function passwordRow(room, reload) {
  const input = el('input', { type: 'password', maxlength: 100, autocomplete: 'new-password',
    placeholder: room.password ? 'Neues Passwort' : 'Passwort (optional)', 'aria-label': `Passwort für ${room.name}`, dataset: { keep: `password-${room.id}` } });
  const save = async (password) => {
    try {
      await api(`api/rooms/${room.id}`, { method: 'PATCH', body: { password } });
      toast(password ? 'Passwort gespeichert' : 'Passwort entfernt');
      input.value = '';
      reload();
    } catch (e) { toast(e.message, { kind: 'error' }); }
  };
  const form = el('form', { class: 'room-link' }, input,
    el('button', { class: 'round', type: 'submit', title: 'Passwort speichern', 'aria-label': 'Passwort speichern' }, icon('key')),
    room.password ? el('button', { class: 'round', type: 'button', title: 'Passwort entfernen', 'aria-label': 'Passwort entfernen', onclick: () => save('') }, icon('trash')) : null);
  form.addEventListener('submit', (ev) => {
    ev.preventDefault();
    if (input.value) save(input.value);
  });
  return form;
}

function codeRow(room, reload) {
  return el('div', { class: 'room-link code-row' },
    el('span', { class: 'muted small' }, 'Joincode'),
    el('code', { class: 'join-code' }, room.join_code),
    el('button', { class: 'round', title: 'Code kopieren', 'aria-label': 'Joincode kopieren',
      onclick: async () => toast(await copyText(room.join_code) ? 'Code kopiert' : 'Kopieren fehlgeschlagen') }, icon('copy')),
    el('button', { class: 'round', title: 'Neuen Code erzeugen', 'aria-label': 'Neuen Joincode erzeugen', onclick: async () => {
      try {
        await api(`api/rooms/${room.id}/code`, { method: 'POST' });
        toast('Neuer Code erzeugt');
        reload();
      } catch (e) { toast(e.message, { kind: 'error' }); }
    } }, icon('sync')));
}

function roomNote(room, i, reload, me) {
  const item = el('li', { class: `note room ${NOTE_COLORS[i % NOTE_COLORS.length]} ${i % 2 ? 'tilt-r' : 'tilt-l'}` },
    roomHead(room,
      room.password ? el('span', { class: 'badge', title: 'Mit Passwort' }, icon('lock')) : null,
      room.listed ? el('span', { class: 'badge', title: 'In der öffentlichen Raumliste' }, icon('globe'), 'öffentlich') : null,
      room.shared ? el('span', { class: 'badge', title: 'Für alle WatchMaster sichtbar' }, icon('eye'), 'geteilt') : null),
    linkRow(room),
    room.join_code ? codeRow(room, reload) : null,
    passwordRow(room, reload),
    listedSwitch(room, reload),
    me.logged_in ? sharedSwitch(room, reload) : null,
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
    roomHead(room),
    el('p', { class: 'muted small owner-line' }, icon('crown'), `von ${room.owner || 'einem anderen WatchMaster'}`),
    linkRow(room),
    el('div', { class: 'room-actions' },
      el('a', { class: 'button primary small', href: room.invite_url }, icon('door'), 'Beitreten')));
}

async function roomsView(me, signal, connection) {
  const guest = !me.logged_in;
  const list = el('ul', { class: 'rooms' });
  const sharedList = el('ul', { class: 'rooms' });
  const sharedBox = el('div', { class: 'hidden' }, el('h2', {}, 'Räume anderer WatchMaster'), sharedList);
  let previous = new Set();
  const reload = async (read = api) => {
    try {
      let rooms;
      try {
        rooms = await read('api/rooms');
      } catch (e) {
        // no room made in this browser yet
        if (guest && e.status === 401) rooms = [];
        else throw e;
      }
      const mine = rooms.filter((r) => r.mine);
      const others = rooms.filter((r) => !r.mine);
      const append = (target, room, item) => {
        if (!previous.has(room.id)) item.classList.add('enter');
        target.append(item);
      };
      keepInputs(list, () => {
        clear(list);
        if (!mine.length) list.append(el('li', { class: 'muted center' }, 'Noch keine Räume – leg oben einen an.'));
        mine.forEach((r, i) => append(list, r, roomNote(r, i, reload, me)));
      });
      keepInputs(sharedList, () => {
        clear(sharedList);
        others.forEach((r, i) => append(sharedList, r, sharedNote(r, i)));
      });
      previous = new Set(rooms.map((r) => r.id));
      sharedBox.classList.toggle('hidden', !others.length);
    } catch (e) {
      if (!signal.aborted) toast(e.message, { kind: 'error' });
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
  await reload(connection.read);
  if (!signal.aborted) {
    const timer = setInterval(reload, 30000);
    signal.addEventListener('abort', () => clearInterval(timer), { once: true });
  }
  return [
    guest
      ? intro('Was schauen wir heute?', 'Leg einen Raum an, ganz ohne Konto, und schick den Link oder Joincode an deine Leute.')
      : intro(`Hey ${me.name}!`, 'Leg einen Raum an und schick den Link an deine Leute.'),
    el('div', { class: 'stack' },
      note('peach', 'tilt-r',
        el('span', { class: 'doodle' }, icon('film')),
        el('h2', {}, 'Neuer Raum'), form,
        guest ? el('p', { class: 'small muted' },
          'Dieser Browser merkt sich, dass die Räume dir gehören. Löschst du seine Daten, kannst du sie nicht mehr verwalten. ',
          el('a', { href: 'auth/login' }, 'Mit Discord anmelden'), ' geht auch.') : null,
        me.room_idle_days ? el('p', { class: 'small muted' },
          `Nach ${me.room_idle_days} ${me.room_idle_days === 1 ? 'Tag' : 'Tagen'} ohne Besuch wird ein Raum automatisch gelöscht.`) : null),
      el('div', {}, el('h2', {}, 'Deine Räume'), list),
      sharedBox),
  ];
}

function joinNote() {
  const input = el('input', { name: 'code', maxlength: 9, placeholder: 'z. B. K7MP2Q', required: true, autocomplete: 'off',
    autocapitalize: 'characters', spellcheck: false, 'aria-label': 'Joincode', class: 'code-input' });
  const form = el('form', { class: 'create' }, input, el('button', { class: 'primary', type: 'submit' }, icon('door'), 'Beitreten'));
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      const r = await api(`api/code/${encodeURIComponent(input.value.trim())}`);
      location.assign(r.url);
    } catch (e) { toast(e.message, { kind: 'error' }); }
  });
  return note('mint', 'tilt-l',
    el('span', { class: 'doodle' }, icon('hash')),
    el('h2', {}, 'Mit Joincode beitreten'),
    form,
    el('p', { class: 'small muted' }, 'Den Code bekommst du von der Person, der der Raum gehört.'));
}

function publicSection(signal, connection) {
  const list = el('ul', { class: 'rooms public-rooms' });
  const box = el('div', { class: 'hidden' }, el('h2', {}, 'Öffentliche Räume'), list);
  const load = async (read = api) => {
    let rooms;
    try { rooms = await read('api/public'); } catch { return; }
    clear(list);
    rooms.forEach((r, i) => list.append(el('li', { class: `note room ${NOTE_COLORS[(i + 1) % NOTE_COLORS.length]} ${i % 2 ? 'tilt-l' : 'tilt-r'}` },
      el('div', { class: 'room-head' },
        el('a', { class: 'room-name', href: r.url, text: r.name }),
        el('span', { class: 'spacer' }),
        r.password ? el('span', { class: 'badge', title: 'Mit Passwort' }, icon('lock'), 'Passwort') : null,
        el('span', { class: r.online > 0 ? 'badge live' : 'badge' }, icon('users'), `${r.online} online`)),
      el('p', { class: 'muted small owner-line' }, icon('crown'), `von ${r.owner}`),
      el('div', { class: 'room-actions' }, el('a', { class: 'button primary small', href: r.url }, icon('door'), 'Beitreten')))));
    box.classList.toggle('hidden', !rooms.length);
  };
  load(connection.read);
  const timer = setInterval(load, 30000);
  signal.addEventListener('abort', () => clearInterval(timer), { once: true });
  return box;
}

export async function mount(app, { signal, refresh, connection }) {
  let me;
  try {
    me = await connection.read('api/me');
  } catch (e) {
    clear(app).append(el('p', { class: 'error center' }, `Server nicht erreichbar: ${e.message}`));
    return;
  }
  if (signal.aborted) return;
  const parts = [header(me, refresh)];
  const denied = deniedNote();
  // whoever is here to watch needs the join code first, not the login
  const join = () => el('div', { class: 'stack join-stack' }, joinNote(), publicSection(signal, connection));
  const visitor = !me.can_create && !me.logged_in;
  if (visitor) {
    parts.push(intro('Was schauen wir heute?',
      'YouTube zusammen schauen – synchron, ohne Werbung und mit SponsorBlock. Zum Mitschauen brauchst du nur einen Einladungslink oder Joincode.'));
  }
  if (denied) parts.push(denied);
  if (me.can_create) parts.push(...await roomsView(me, signal, connection));
  else if (visitor) parts.push(join(), ...loginView(me));
  else parts.push(...noPermissionView(me));
  if (signal.aborted) return;
  if (!visitor) parts.push(join());
  parts.push(footer());
  clear(app).append(...parts);
}
