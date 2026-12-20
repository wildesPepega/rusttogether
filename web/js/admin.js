import { animateEscape, api, avatar, brand, clear, closeDialog, confirmDialog, el, leave, toast } from './api.js';
import { icon } from './icons.js';

function card(color, symbol, title, ...content) {
  return el('section', { class: `note ${color}` },
    el('h2', { class: 'row' }, icon(symbol), title), ...content);
}

function personRow(person, ...actions) {
  return el('li', { class: 'person' }, avatar(person),
    el('div', {}, el('strong', {}, person.name || person.note || 'Discord-Konto'),
      el('div', { class: 'small muted' }, person.id),
      person.name && person.note ? el('div', { class: 'small' }, person.note) : null),
    ...actions);
}

function watchmasters(data) {
  const id = el('input', { name: 'id', inputmode: 'numeric', pattern: '[0-9]{15,20}', required: true,
    maxlength: 20, placeholder: '15 bis 20 Ziffern', autocomplete: 'off' });
  const note = el('input', { name: 'note', maxlength: 60, placeholder: 'z. B. Spitzname' });
  const submit = el('button', { type: 'submit', class: 'primary' }, icon('user-plus'), 'Hinzufügen');
  const form = el('form', { class: 'admin-form' },
    el('label', {}, 'Discord-ID', id), el('label', {}, 'Notiz (optional)', note), submit);
  const recent = el('details', {}, el('summary', {}, 'Zuletzt mit Discord angemeldet'));
  const choices = el('ul', { class: 'people' });
  recent.append(choices);
  const list = el('ul', { class: 'people' });
  const fixed = el('ul', { class: 'people' });
  for (const p of data.admins) fixed.append(personRow(p, el('span', { class: 'badge' }, icon('shield'), 'Admin')));
  for (const p of data.configured) {
    if (!data.admins.some((a) => a.id === p.id)) fixed.append(personRow(p));
  }

  function render(next, added) {
    data = next;
    clear(choices);
    recent.hidden = !data.known.length;
    for (const p of data.known) {
      choices.append(personRow(p, el('button', { class: 'small', onclick: () => {
        id.value = p.id;
        note.value = '';
        updateAction();
        recent.open = false;
        note.focus();
      } }, 'Auswählen')));
    }
    clear(list);
    if (!data.watchmasters.length) list.append(el('li', { class: 'muted small' }, 'Noch keine zusätzlichen WatchMaster.'));
    for (const p of data.watchmasters) {
      const row = personRow(p,
        el('button', { class: 'round small', title: 'Notiz bearbeiten', 'aria-label': 'Notiz bearbeiten', onclick: () => {
          id.value = p.id;
          note.value = p.note;
          updateAction();
          note.focus();
        } }, icon('pencil')),
        el('button', { class: 'round small danger', title: 'Entfernen', 'aria-label': 'Entfernen', onclick: async () => {
          if (!await confirmDialog({
            title: `${p.name || p.note || p.id} als WatchMaster entfernen?`,
            text: 'Bestehende Räume bleiben erhalten. Rechte aus der Serverkonfiguration oder einer Discord-Rolle gelten weiterhin.',
            confirm: 'Entfernen', danger: true, iconName: 'trash',
          })) return;
          try {
            const result = await api(`api/admin/watchmasters/${p.id}`, { method: 'DELETE' });
            if (id.value === p.id) form.reset();
            leave(row, () => render(result));
            toast('WatchMaster entfernt');
          } catch (e) { toast(e.message, { kind: 'error' }); }
        } }, icon('trash')));
      if (p.id === added) row.classList.add('enter');
      list.append(row);
    }
    updateAction();
  }
  function updateAction() {
    const existing = data.watchmasters.some((p) => p.id === id.value);
    submit.replaceChildren(icon(existing ? 'check' : 'user-plus'), existing ? 'Notiz speichern' : 'Hinzufügen');
  }
  id.addEventListener('input', () => {
    note.value = data.watchmasters.find((p) => p.id === id.value)?.note || '';
    updateAction();
  });
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const body = { id: id.value, note: note.value };
    submit.disabled = true;
    try {
      const result = await api('api/admin/watchmasters', { method: 'POST', body });
      form.reset();
      render(result, body.id);
      toast('WatchMaster gespeichert');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { submit.disabled = false; }
  });
  render(data);
  return card('mint', 'crown', 'WatchMaster',
    el('p', {}, 'Freigeschaltete Personen können sofort eigene Räume erstellen.'),
    recent, form, list, el('h3', {}, 'Fest eingerichtet'), fixed,
    data.roles ? el('p', { class: 'small muted' }, 'Auch die konfigurierte Discord-Rolle erlaubt das Erstellen von Räumen.') : null);
}

function cleanup({ settings, limits, rooms }) {
  const field = (key, title, unit, hint) => el('label', {}, title,
    el('span', { class: 'row' }, el('input', { type: 'number', name: key, required: true,
      min: 0, max: Math.max(limits[key], settings[key]), value: settings[key] }), unit),
    el('span', { class: 'small muted' }, hint));
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const form = el('form', { class: 'admin-form' },
    field('cache_ttl_minutes', 'Ungenutzte Videos löschen nach', 'Minuten',
      'Gilt auch für Downloads und Vorschaubilder. Laufende Videos bleiben im Cache.'),
    field('room_idle_days', 'Leere Räume löschen nach', 'Tagen',
      'Ab dem letzten Besuch. Dabei gehen auch Einladungslink, Warteschlange und Verlauf verloren.'),
    el('p', { class: 'small' }, 'Mit 0 schaltest du die jeweilige Frist aus. Das Größenlimit für den Cache bleibt bestehen.'), save);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const body = {};
    for (const key of Object.keys(settings)) {
      const value = form.elements[key].valueAsNumber;
      if (value !== settings[key]) body[key] = value;
    }
    if (!Object.keys(body).length) return toast('Keine Änderungen');
    const days = body.room_idle_days;
    if (days && (!settings.room_idle_days || days < settings.room_idle_days)) {
      if (!await confirmDialog({ title: 'Löschfrist aktivieren?',
        text: `Beim nächsten Aufräumen werden Räume nach ${days} ${days === 1 ? 'Tag' : 'Tagen'} ohne Besuch unwiderruflich gelöscht.`,
        confirm: 'Frist übernehmen', danger: true, iconName: 'broom' })) return;
    }
    save.disabled = true;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body });
      settings = result.settings;
      for (const key of Object.keys(settings)) form.elements[key].value = settings[key];
      toast('Löschfristen gespeichert');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  });
  return card('peach', 'broom', 'Automatisch aufräumen',
    el('span', { class: 'badge' }, icon('door'), rooms === 1 ? '1 Raum' : `${rooms} Räume`),
    form, el('p', { class: 'small muted' }, 'Der Server prüft Videos jede Minute und Räume stündlich sowie beim Start.'));
}

async function fill(container, read = api) {
  try {
    const data = await read('api/admin');
    clear(container).append(watchmasters(data), cleanup(data));
  } catch (e) {
    clear(container).append(el('p', { class: 'error center' }, e.message));
  }
}

export function mount(app, { connection }) {
  const header = el('header', { class: 'topbar' }, brand(), el('span', { class: 'spacer' }),
    el('a', { class: 'button small', href: './' }, icon('arrow-left'), 'Räume'));
  const grid = el('main', { class: 'admin-grid' });
  clear(app).append(header, el('h1', {}, 'Verwaltung'), grid);
  return fill(grid, connection.read);
}

/** Keep the room, playing video and current tab mounted while managing the server. */
export function openAdmin(app) {
  const grid = el('div', { class: 'admin-grid' }, el('p', { role: 'status' }, 'Lädt…'));
  const dialog = animateEscape(el('dialog', { class: 'admin-modal', 'aria-labelledby': 'admin-title' },
    el('div', { class: 'row admin-head' },
      el('h2', { id: 'admin-title' }, icon('shield'), ' Verwaltung'),
      el('button', { class: 'small', onclick: () => closeDialog(dialog) }, icon('close'), 'Zurück zum Raum')),
    grid, el('div', { class: 'admin-toasts', 'aria-live': 'polite' })));
  dialog.addEventListener('close', () => dialog.remove(), { once: true });
  app.append(dialog);
  dialog.showModal();
  fill(grid);
}
