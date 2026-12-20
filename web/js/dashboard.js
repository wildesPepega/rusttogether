import { api, el, clear, copyText, toast } from './api.js';

const app = document.getElementById('app');

function header(me) {
  return el('header', { class: 'topbar' },
    el('div', { class: 'brand' }, el('span', { class: 'logo' }, '▶'), 'rusttogether'),
    me && me.logged_in
      ? el('div', { class: 'user' },
        me.avatar ? el('img', { class: 'avatar', src: me.avatar, alt: '' }) : null,
        el('span', { text: me.name }),
        el('button', { class: 'ghost', onclick: logout }, 'Abmelden'))
      : null);
}

async function logout() {
  try {
    await api('auth/logout', { method: 'POST' });
  } catch (e) {
    toast(e.message, { kind: 'error' });
  }
  location.reload();
}

function loginView() {
  return el('section', { class: 'card hero' },
    el('h1', {}, 'Zusammen YouTube schauen'),
    el('p', { class: 'muted' },
      'Werbefrei, synchron und mit SponsorBlock. Räume erstellen dürfen nur freigeschaltete Personen. '
      + 'Gäste kommen einfach über den Einladungslink in den Raum.'),
    el('a', { class: 'button primary', href: 'auth/login' }, 'Mit Discord anmelden'));
}

function noPermissionView() {
  return el('section', { class: 'card' },
    el('h2', {}, 'Du darfst keine Räume erstellen'),
    el('p', { class: 'muted' },
      'Dein Discord-Konto ist nicht freigeschaltet. Frag die Person, die diesen Server betreibt. '
      + 'Über einen Einladungslink kannst du trotzdem jedem Raum beitreten.'));
}

function roomRow(room, reload) {
  const link = el('input', { class: 'link-field', readonly: true, value: room.invite_url, 'aria-label': 'Einladungslink' });
  link.addEventListener('focus', () => link.select());
  return el('li', { class: 'room' },
    el('div', { class: 'room-head' },
      el('a', { class: 'room-name', href: room.invite_url, text: room.name }),
      el('span', { class: room.online > 0 ? 'badge live' : 'badge' }, `${room.online} online`)),
    el('div', { class: 'room-link' },
      link,
      el('button', {
        onclick: async () => toast(await copyText(room.invite_url) ? 'Link kopiert' : 'Kopieren fehlgeschlagen'),
      }, 'Kopieren')),
    el('div', { class: 'room-actions' },
      el('a', { class: 'button', href: room.invite_url }, 'Öffnen'),
      el('button', {
        onclick: async () => {
          if (!confirm(`Neuen Link für „${room.name}“ erzeugen? Der alte Link funktioniert dann nicht mehr.`)) return;
          try {
            await api(`api/rooms/${room.id}/invite`, { method: 'POST' });
            toast('Neuer Link erzeugt');
            reload();
          } catch (e) { toast(e.message, { kind: 'error' }); }
        },
      }, 'Link erneuern'),
      el('button', {
        class: 'danger',
        onclick: async () => {
          if (!confirm(`Raum „${room.name}“ wirklich löschen?`)) return;
          try {
            await api(`api/rooms/${room.id}`, { method: 'DELETE' });
            reload();
          } catch (e) { toast(e.message, { kind: 'error' }); }
        },
      }, 'Löschen')));
}

async function roomsView() {
  const list = el('ul', { class: 'rooms' });
  const section = el('section', { class: 'card' }, el('h2', {}, 'Deine Räume'), list);
  const reload = async () => {
    try {
      const rooms = await api('api/rooms');
      clear(list);
      if (!rooms.length) list.append(el('li', { class: 'muted' }, 'Noch keine Räume.'));
      for (const r of rooms) list.append(roomRow(r, reload));
    } catch (e) {
      toast(e.message, { kind: 'error' });
    }
  };
  const name = el('input', { name: 'name', maxlength: 60, placeholder: 'Name des Raums, z. B. Filmabend', required: true });
  const form = el('form', { class: 'create' }, name, el('button', { class: 'primary', type: 'submit' }, 'Raum erstellen'));
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      await api('api/rooms', { method: 'POST', body: { name: name.value } });
      name.value = '';
      reload();
    } catch (e) { toast(e.message, { kind: 'error' }); }
  });
  await reload();
  setInterval(reload, 30000);
  return [el('section', { class: 'card' }, el('h2', {}, 'Neuer Raum'), form), section];
}

async function main() {
  let me;
  try {
    me = await api('api/me');
  } catch (e) {
    clear(app).append(el('p', { class: 'error' }, `Server nicht erreichbar: ${e.message}`));
    return;
  }
  const parts = [header(me)];
  if (!me.logged_in) parts.push(loginView());
  else if (!me.can_create) parts.push(noPermissionView());
  else parts.push(...await roomsView());
  clear(app).append(...parts);
}

main();
