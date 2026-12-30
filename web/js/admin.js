import { animateEscape, api, avatar, brand, clear, closeDialog, confirmDialog, el, leave, setAppName, toast } from './api.js';
import { footer } from './footer.js';
import { icon } from './icons.js';
import { EVENTS, setEnabledEvents, testEvent, testedEvent } from './events.js';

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

const CLEANUP_KEYS = ['cache_ttl_minutes', 'room_idle_days'];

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
    for (const key of CLEANUP_KEYS) {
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
      for (const key of CLEANUP_KEYS) form.elements[key].value = settings[key];
      toast('Löschfristen gespeichert');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  });
  return card('peach', 'broom', 'Automatisch aufräumen',
    el('span', { class: 'badge' }, icon('door'), rooms === 1 ? '1 Raum' : `${rooms} Räume`),
    form, el('p', { class: 'small muted' }, 'Der Server prüft Videos jede Minute und Räume stündlich sowie beim Start.'));
}

export const CREATION = [
  ['watchmasters', 'Nur WatchMaster', 'Nur freigeschaltete Discord-Konten: unter Admin eingetragen, per RT_ALLOWED_USER_IDS oder Discord-Rolle.'],
  ['discord', 'Alle mit Discord-Login', 'Jedes Discord-Konto kann nach dem Login Räume erstellen.'],
  ['everyone', 'Alle, auch ohne Login', 'Räume gehören dann dem Browser, höchstens 10 pro Browser. Wie viele pro Stunde neu dazukommen, begrenzt der Server.'],
];

function rooms({ settings }) {
  const radios = CREATION.map(([value, title, hint]) => el('label', { class: 'check top' },
    el('input', { type: 'radio', name: 'room_creation', value, checked: settings.room_creation === value }),
    el('span', {}, title, el('small', { class: 'muted block' }, hint))));
  const form = el('form', { class: 'admin-form' }, ...radios);
  form.addEventListener('change', async () => {
    const value = form.elements.room_creation.value;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body: { room_creation: value } });
      settings.room_creation = result.settings.room_creation;
      toast('Gespeichert');
    } catch (e) {
      form.elements.room_creation.value = settings.room_creation;
      toast(e.message, { kind: 'error' });
    }
  });
  const only = el('input', { type: 'checkbox', checked: settings.login_watchmasters_only });
  only.addEventListener('change', async () => {
    only.disabled = true;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body: { login_watchmasters_only: only.checked } });
      settings.login_watchmasters_only = result.settings.login_watchmasters_only;
      toast('Gespeichert');
    } catch (e) {
      only.checked = settings.login_watchmasters_only;
      toast(e.message, { kind: 'error' });
    } finally { only.disabled = false; }
  });
  return card('green', 'door', 'Wer darf Räume erstellen?', form,
    el('h3', {}, 'Discord-Login'),
    el('label', { class: 'check top' }, only, el('span', {}, 'Nur wer Räume erstellen darf',
      el('small', { class: 'muted block' }, 'Andere Konten werden auf der Startseite abgewiesen. In einem Raum können sie sich anmelden, aber nur für diesen Besuch: Beim Verlassen werden sie abgemeldet.'))));
}

function rateLimits({ settings }) {
  const body = el('div', { class: 'limits' });
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const reset = el('button', { type: 'button', class: 'ghost' }, icon('undo'), 'Standardwerte');
  const form = el('form', { class: 'admin-form' }, body, el('div', { class: 'row' }, save, reset));
  const render = () => {
    clear(body).append(...settings.rate_limits.map((l) => el('label', { class: 'limit' },
      el('span', {}, l.title, el('small', { class: 'muted block' }, l.fixed
        ? [icon('lock'), ` ${l.unit} · festgelegt durch ${l.fixed}`]
        : `${l.unit} · Standard ${l.default}`)),
      el('input', { type: 'number', name: l.key, required: true, min: l.min, max: l.max, step: 1, value: l.value, disabled: !!l.fixed }))));
    reset.disabled = settings.rate_limits.every((l) => l.fixed || l.value === l.default);
  };
  render();
  const send = async (changes, message) => {
    save.disabled = true;
    try {
      settings = (await api('api/admin/settings', { method: 'PATCH', body: { rate_limits: changes } })).settings;
      render();
      toast(message);
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  };
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const changes = {};
    for (const l of settings.rate_limits) {
      const value = form.elements[l.key].valueAsNumber;
      // the default is not stored, so a later version may change it
      if (!l.fixed && value !== l.value) changes[l.key] = value === l.default ? null : value;
    }
    if (!Object.keys(changes).length) return toast('Keine Änderungen');
    send(changes, 'Limits gespeichert');
  });
  const tunnel = el('input', { type: 'checkbox', checked: settings.cloudflared, disabled: !!settings.cloudflared_fixed });
  tunnel.addEventListener('change', async () => {
    tunnel.disabled = true;
    try {
      await api('api/admin/settings', { method: 'PATCH', body: { cloudflared: tunnel.checked } });
      toast(tunnel.checked ? 'cloudflared-Tunnel an' : 'cloudflared-Tunnel aus');
    } catch (e) {
      tunnel.checked = !tunnel.checked;
      toast(e.message, { kind: 'error' });
    } finally { tunnel.disabled = false; }
  });
  reset.addEventListener('click', () => send(
    Object.fromEntries(settings.rate_limits.filter((l) => !l.fixed).map((l) => [l.key, null])), 'Standardwerte gesetzt'));
  return card('mint', 'shield', 'Limits',
    el('p', {}, 'Schützen den Server vor Überlastung und dem Ausprobieren von Passwörtern. Änderungen gelten sofort.'),
    el('label', { class: 'check top' }, tunnel, el('span', {}, 'Server läuft hinter einem cloudflared-Tunnel',
      el('small', { class: 'muted block' }, settings.cloudflared_fixed ? [icon('lock'), ` Festgelegt durch ${settings.cloudflared_fixed}`]
        : 'Erkennt Besucher an der IP, die Cloudflare meldet. Nur einschalten, wenn der Server ausschließlich über den Tunnel erreichbar ist. Sonst lassen sich die Limits umgehen.'))),
    form,
    el('p', { class: 'small muted' }, '0 schaltet ein Limit aus, außer bei „gleichzeitig“. '
      + 'Umgebungsvariablen, .env oder Startargumente legen ein Limit fest. Dann ist es hier gesperrt.'));
}

function youtubeCookies({ settings }) {
  const state = el('span', { class: 'badge' });
  const text = el('textarea', { name: 'youtube_cookies', rows: 5, autocomplete: 'off', spellcheck: false, required: true,
    placeholder: '# Netscape HTTP Cookie File' });
  const file = el('input', { type: 'file', accept: '.txt,text/plain' });
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const remove = el('button', { class: 'ghost', type: 'button' }, icon('trash'), 'Löschen');
  const form = el('form', { class: 'admin-form' },
    el('label', {}, 'Datei cookies.txt', file), el('label', {}, 'oder Inhalt einfügen', text),
    el('div', { class: 'row' }, save, remove));
  const show = ({ stored, file: configured }) => {
    const until = stored?.expires ? ` (bis ${new Date(stored.expires * 1000).toLocaleDateString('de-DE')})` : '';
    clear(state).append(icon(stored?.login ? 'check' : 'info'), stored
      ? (stored.login ? `Anmeldung gespeichert${until}` : 'Ohne gültige Anmeldung')
      : configured ? 'Datei aus RT_YTDLP_COOKIES' : 'Keine Cookies');
    remove.hidden = !stored;
  };
  show(settings.youtube_cookies);
  const send = async (value) => {
    save.disabled = remove.disabled = true;
    try {
      const { youtube_cookies: now } = (await api('api/admin/settings', { method: 'PATCH', body: { youtube_cookies: value } })).settings;
      show(now);
      form.reset();
      if (now.stored && !now.stored.login) toast('Gespeichert, aber ohne YouTube-Anmeldung. Melde dich vor dem Export bei YouTube an.', { kind: 'error', timeout: 9000 });
      else toast(now.stored ? 'Cookies gespeichert' : 'Cookies gelöscht');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = remove.disabled = false; }
  };
  file.addEventListener('change', async () => {
    if (file.files[0]) text.value = await file.files[0].text();
  });
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    send(text.value);
  });
  remove.addEventListener('click', async () => {
    if (await confirmDialog({ title: 'YouTube-Cookies löschen?', text: 'YouTube-Videos werden dann wieder ohne Konto geladen.', confirm: 'Löschen', danger: true, iconName: 'trash' })) send('-');
  });
  return card('peach', 'key', 'YouTube-Cookies', state,
    el('p', {}, 'Hilft, wenn YouTube den Server blockiert („Anmeldung erforderlich“) oder Videos eine Altersprüfung haben.'), form,
    el('p', { class: 'small muted' },
      'Cookies sind wie ein Passwort: Nimm ein Zweitkonto, YouTube kann es sperren. Öffne ein privates Fenster, melde dich bei YouTube an, '
      + 'exportiere mit einem Add-on wie „Get cookies.txt LOCALLY“ und schließ das Fenster, ohne dich abzumelden. '
      + 'Gespeichert werden nur Cookies von YouTube und Google. Sie bleiben auf dem Server und werden hier nie wieder angezeigt.'));
}

function gifs({ settings }) {
  const key = el('input', { name: 'klipy_key', maxlength: 100, autocomplete: 'off', spellcheck: false,
    value: settings.klipy_key, placeholder: 'App-Key von KLIPY' });
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const form = el('form', { class: 'admin-form' }, el('label', {}, 'KLIPY-Schlüssel', key), save);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    save.disabled = true;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body: { klipy_key: key.value } });
      key.value = result.settings.klipy_key;
      toast(key.value ? 'GIFs sind an' : 'GIFs sind aus');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  });
  return card('rose', 'gif', 'GIFs im Chat', form,
    el('p', { class: 'small muted' },
      'Leer lassen schaltet GIFs aus. Den Schlüssel gibt es kostenlos im KLIPY-Partnerbereich. '
      + 'Er steht sichtbar in der Seite, weil Browser KLIPY direkt fragen müssen. Ein Proxy über diesen Server ist laut KLIPY nicht erlaubt.'));
}

export const JELLYFIN_AUDIO = [
  ['room', 'Eine Tonspur für alle', 'Wer ein Video einreiht, wählt die Sprache. Jellyfin wandelt jedes Video nur einmal um.'],
  ['viewer', 'Jeder wählt selbst', 'Im Player unter dem Zahnrad. Jede gewählte Sprache ist eine eigene Umwandlung: mehr Last für Jellyfin und diesen Server.'],
];

function jellyfin({ settings }) {
  const jf = settings.jellyfin;
  const url = el('input', { name: 'jellyfin_url', type: 'url', autocomplete: 'off', spellcheck: false, value: jf.url, placeholder: 'https://jellyfin.example.de' });
  const key = el('input', { name: 'jellyfin_key', type: 'password', autocomplete: 'new-password', spellcheck: false, maxlength: 128,
    placeholder: jf.key_set ? 'gespeichert (leer lassen zum Behalten)' : 'API-Schlüssel aus Jellyfin' });
  const user = el('select', { name: 'jellyfin_user', 'aria-label': 'Jellyfin-Benutzer' });
  const resetUser = () => clear(user).append(el('option', { value: jf.user }, jf.user ? (jf.user_name || 'Gespeicherter Benutzer') : 'Erst Benutzer laden'));
  resetUser();
  const load = el('button', { type: 'button' }, icon('users'), 'Benutzer laden');
  const radios = JELLYFIN_AUDIO.map(([value, title, hint]) => el('label', { class: 'check top' },
    el('input', { type: 'radio', name: 'jellyfin_audio', value, checked: jf.audio === value }),
    el('span', {}, title, el('small', { class: 'muted block' }, hint))));
  const bitrate = el('input', { name: 'jellyfin_bitrate', type: 'number', min: 1, max: 200, step: 1, value: jf.bitrate, required: true });
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const disconnect = el('button', { type: 'button', class: 'ghost' }, icon('close'), 'Trennen');
  const state = el('span', { class: 'badge' });
  const showState = (j) => {
    const on = j.url && j.key_set && j.user;
    clear(state).append(icon(on ? 'check' : 'info'), on ? (j.user_name ? `Verbunden als ${j.user_name}` : 'Verbunden') : 'Nicht eingerichtet');
    disconnect.hidden = !(j.url || j.key_set);
  };
  showState(jf);

  load.addEventListener('click', async () => {
    load.disabled = true;
    try {
      const users = await api('api/admin/jellyfin/users', { method: 'POST', body: { url: url.value, key: key.value } });
      const keep = user.value;
      clear(user).append(...users.map((u) => el('option', { value: u.id, selected: u.id === keep }, u.name)));
      if (!users.length) toast('Jellyfin hat keine Benutzer geliefert', { kind: 'error' });
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { load.disabled = false; }
  });

  // Quick Connect: sign in as a normal Jellyfin user, no admin rights needed
  const qcButton = el('button', { type: 'button', class: 'accent' }, icon('key'), 'Mit Quick Connect anmelden');
  const qcBox = el('div', { class: 'qc-box', hidden: true });
  let qcRun = 0;
  const qcStop = () => { qcRun++; qcBox.hidden = true; qcButton.disabled = false; };
  qcButton.addEventListener('click', async () => {
    const run = ++qcRun;
    qcButton.disabled = true;
    try {
      const { code } = await api('api/admin/jellyfin/quickconnect', { method: 'POST', body: { url: url.value } });
      if (run !== qcRun) return;
      clear(qcBox).append(
        el('p', {}, 'Öffne Jellyfin mit deinem Konto, tippe oben rechts auf dein Profil und dann auf ', el('strong', {}, 'Quick Connect'), '. Gib dort diesen Code ein:'),
        el('div', { class: 'qc-code' }, code),
        el('p', { class: 'small muted row' }, el('span', { class: 'spinner' }), 'Warte auf deine Bestätigung…'),
        el('button', { type: 'button', class: 'ghost', onclick: qcStop }, icon('close'), 'Abbrechen'));
      qcBox.hidden = false;
      while (run === qcRun) {
        await new Promise((r) => setTimeout(r, 2000));
        if (run !== qcRun) return;
        const res = await api('api/admin/jellyfin/quickconnect/poll', { method: 'POST', body: {} });
        if (res.state === 'done') {
          Object.assign(jf, res.settings.jellyfin);
          url.value = jf.url;
          resetUser();
          showState(jf);
          qcStop();
          toast(`Angemeldet als ${jf.user_name}`);
          return;
        }
      }
    } catch (e) {
      if (run === qcRun) { qcStop(); toast(e.message, { kind: 'error' }); }
    }
  });

  const form = el('form', { class: 'admin-form' },
    el('label', {}, 'Adresse', url),
    el('div', { class: 'row' }, qcButton),
    qcBox,
    el('details', { class: 'jf-key' },
      el('summary', {}, 'Oder als Jellyfin-Admin mit API-Schlüssel'),
      el('label', {}, 'API-Schlüssel', key),
      el('label', {}, 'Benutzer (dessen Bibliotheken sieht man)', el('div', { class: 'row' }, user, load))),
    el('fieldset', { class: 'plain' }, el('legend', {}, 'Tonspur'), ...radios),
    el('label', {}, 'Höchste Bitrate (Mbit/s)', bitrate),
    el('div', { class: 'row' }, save, disconnect));

  const send = async (body, done) => {
    save.disabled = true;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body });
      Object.assign(jf, result.settings.jellyfin);
      key.value = '';
      key.placeholder = jf.key_set ? 'gespeichert (leer lassen zum Behalten)' : 'API-Schlüssel aus Jellyfin';
      url.value = jf.url;
      showState(jf);
      toast(done);
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  };
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    send({
      jellyfin_url: url.value,
      jellyfin_key: key.value,
      jellyfin_user: user.value,
      jellyfin_audio: form.elements.jellyfin_audio.value || 'room',
      jellyfin_bitrate: Number(bitrate.value),
    }, 'Jellyfin gespeichert');
  });
  disconnect.addEventListener('click', async () => {
    const ok = await confirmDialog({
      title: 'Jellyfin trennen?',
      text: 'Adresse, Schlüssel und Benutzer werden gelöscht. Jellyfin-Videos in Räumen lassen sich dann nicht mehr abspielen.',
      confirm: 'Trennen', danger: true,
    });
    if (!ok) return;
    qcStop();
    send({ jellyfin_url: '', jellyfin_key: '-', jellyfin_user: '' }, 'Jellyfin getrennt').then(resetUser);
  });

  return card('mint', 'film', 'Jellyfin', state, form,
    el('p', { class: 'small muted' },
      'Nur Admins sehen Jellyfin im Raum und reihen daraus ein, alle im Raum schauen mit. '
      + 'Videos laufen über diesen Server, Jellyfin wandelt sie dafür um. Der Schlüssel bleibt auf dem Server. '
      + 'Quick Connect meldet dich mit deinem eigenen Jellyfin-Konto an: Alles im Raum läuft dann über dein Konto. '
      + 'Als Jellyfin-Admin kannst du stattdessen unter Dashboard › API-Schlüssel einen Schlüssel erstellen.'));
}

function events({ settings }) {
  const list = el('ul', { class: 'people' });
  const render = () => clear(list).append(...EVENTS.map((e) => {
    const box = el('input', { type: 'checkbox', checked: settings.events[e.id] });
    box.addEventListener('change', async () => {
      box.disabled = true;
      try {
        settings = (await api('api/admin/settings', { method: 'PATCH', body: { events: { [e.id]: box.checked } } })).settings;
        setEnabledEvents(EVENTS.filter((x) => settings.events[x.id]).map((x) => x.id));
        toast(`${e.title} ${box.checked ? 'an' : 'aus'}`);
      } catch (err) {
        box.checked = !box.checked;
        toast(err.message, { kind: 'error' });
      } finally { box.disabled = false; }
    });
    const testing = testedEvent() === e.id;
    return el('li', { class: 'person' },
      el('div', {}, el('label', { class: 'check top' }, box, el('span', {}, el('strong', {}, e.title),
        el('small', { class: 'muted block' }, `${e.when}: ${e.text}`)))),
      el('button', { class: testing ? 'small accent' : 'small', type: 'button', onclick: () => {
        testEvent(testing ? null : e.id);
        toast(testing ? 'Test beendet' : `${e.title} läuft jetzt nur in diesem Tab. Geh in einen Raum, um alles zu sehen.`);
        render();
      } }, icon(testing ? 'close' : 'eye'), testing ? 'Beenden' : 'Testen'));
  }));
  render();
  return card('rose', 'sparkle', 'Events', el('p', {}, 'Kleine Effekte an besonderen Tagen. Jeder kann sie im Footer für sich ausschalten.'), list,
    el('p', { class: 'small muted' }, 'Änderungen sehen andere, sobald sie die Seite neu laden. Es zählt die Uhr des Besuchers, nur Silvester läuft nach deutscher Zeit.'));
}

function siteName({ settings }) {
  const name = el('input', { name: 'app_name', maxlength: 40, autocomplete: 'off', value: settings.app_name, placeholder: 'rusttogether' });
  const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
  const form = el('form', { class: 'admin-form' }, el('label', {}, 'Name', name), save);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    save.disabled = true;
    try {
      const result = await api('api/admin/settings', { method: 'PATCH', body: { app_name: name.value } });
      name.value = result.settings.app_name;
      setAppName(name.value);
      toast('Gespeichert');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { save.disabled = false; }
  });
  return card('peach', 'pencil', 'Name der Seite', form,
    el('p', { class: 'small muted' }, 'Ersetzt „rusttogether“ im Logo, im Fenstertitel und im Footer. Leer lassen für den Standard.'));
}

function emotes(data) {
  const input = el('input', { name: 'source', maxlength: 200, required: true, autocomplete: 'off',
    placeholder: 'https://7tv.app/users/… oder /emote-sets/…' });
  const add = el('button', { class: 'primary', type: 'submit' }, icon('plus'), 'Hinzufügen');
  const form = el('form', { class: 'admin-form' }, el('label', {}, '7TV-Link', input), add);
  const list = el('ul', { class: 'people' });
  const render = (sets) => {
    clear(list);
    if (!sets.length) list.append(el('li', { class: 'muted small' }, 'Nur die globalen 7TV-Emotes und die aus der Serverkonfiguration.'));
    for (const s of sets) {
      list.append(el('li', { class: 'person' },
        el('div', {}, el('strong', {}, s.name || s.id),
          el('div', { class: 'small muted' }, s.kind === 'user' ? 'Profil – folgt dem aktiven Emote-Set' : 'Emote-Set')),
        el('button', { class: 'round small danger', title: 'Entfernen', 'aria-label': `${s.name || s.id} entfernen`, onclick: async () => {
          try {
            const result = await api(`api/admin/emote-sets/${s.kind}/${encodeURIComponent(s.id)}`, { method: 'DELETE' });
            render(result.emote_sets);
          } catch (e) { toast(e.message, { kind: 'error' }); }
        } }, icon('trash'))));
    }
  };
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    add.disabled = true;
    try {
      const result = await api('api/admin/emote-sets', { method: 'POST', body: { source: input.value.trim() } });
      input.value = '';
      render(result.emote_sets);
      toast('Emotes hinzugefügt. Neue Gäste sehen sie sofort.');
    } catch (e) { toast(e.message, { kind: 'error' }); }
    finally { add.disabled = false; }
  });
  render(data.emote_sets || []);
  return card('mint', 'smiley', '7TV-Emotes', form, list,
    el('p', { class: 'small muted' }, 'Ein Profil-Link nimmt immer das aktuell aktive Emote-Set dieser Person. Höchstens 20 Einträge.'));
}

async function fill(container, read = api) {
  try {
    const data = await read('api/admin');
    clear(container).append(watchmasters(data), rooms(data), cleanup(data), rateLimits(data), siteName(data), events(data), youtubeCookies(data), jellyfin(data), emotes(data), gifs(data));
  } catch (e) {
    clear(container).append(el('p', { class: 'error center' }, e.message));
  }
}

export function mount(app, { connection }) {
  const header = el('header', { class: 'topbar' }, brand(), el('span', { class: 'spacer' }),
    el('a', { class: 'button small', href: './' }, icon('arrow-left'), 'Räume'));
  const grid = el('main', { class: 'admin-grid' });
  clear(app).append(header, el('h1', {}, 'Verwaltung'), grid, footer());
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
