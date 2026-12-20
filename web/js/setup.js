// First start: Discord app, admin and the basic settings. Needs the code from the server console.
import { api, el, clear, toast, brand, copyText, avatar } from './api.js';
import { icon } from './icons.js';
import { CREATION } from './admin.js';
import { footer } from './footer.js';

const CODE_KEY = 'rt_setup_code';

/** The code from `?code=` (then removed from the address bar) or from this tab's storage. */
function storedCode() {
  const url = new URL(location.href);
  const fromUrl = url.searchParams.get('code');
  if (fromUrl) {
    sessionStorage.setItem(CODE_KEY, fromUrl);
    url.searchParams.delete('code');
    history.replaceState(null, '', url.pathname + url.search);
  }
  return sessionStorage.getItem(CODE_KEY) || '';
}

function note(color, tilt, ...children) {
  return el('section', { class: `note ${color} ${tilt}` }, ...children);
}

function step(n, title, done) {
  return el('h2', { class: 'row step-title' },
    el('span', { class: done ? 'step-num done' : 'step-num' }, done ? icon('check') : String(n)), title);
}

function copyRow(value, label) {
  const field = el('input', { class: 'link-field', readonly: true, value, 'aria-label': label });
  return el('div', { class: 'room-link' }, field,
    el('button', { class: 'round', type: 'button', title: 'Kopieren', 'aria-label': `${label} kopieren`,
      onclick: async () => toast(await copyText(value) ? 'Kopiert' : 'Kopieren fehlgeschlagen') }, icon('copy')));
}

export async function mount(app, { signal }) {
  let code = storedCode();
  const withCode = (path) => `${path}?code=${encodeURIComponent(code)}`;
  const header = el('header', { class: 'topbar' }, brand({ link: false }));
  const body = el('div', { class: 'stack' }, el('p', { class: 'muted center', role: 'status' }, 'Lädt…'));
  clear(app).append(header,
    el('div', { class: 'intro' },
      el('h1', {}, 'Einrichtung'),
      el('p', {}, 'Einmal kurz einrichten, dann geht es los. Danach erreichst du alles Weitere unter Admin.')),
    body, footer());

  async function load() {
    if (!code) return codeForm();
    try {
      render(await api(withCode('api/setup')));
    } catch (e) {
      if (signal.aborted) return;
      if (e.status === 403 || e.status === 429) return codeForm(e.message);
      if (e.status === 404) { location.assign('./'); return; }
      clear(body).append(el('p', { class: 'error center' }, e.message));
    }
  }

  async function post(path, payload) {
    return api(withCode(path), { method: 'POST', body: payload });
  }

  function codeForm(error) {
    const input = el('input', { id: 'setup-code', class: 'code-input', maxlength: 20, autocomplete: 'off', spellcheck: false,
      placeholder: 'z. B. ABCD-EFGH-JKLM', required: true, value: code });
    const form = el('form', { class: 'create' }, input, el('button', { class: 'primary', type: 'submit' }, icon('key'), 'Weiter'));
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      code = input.value.trim();
      sessionStorage.setItem(CODE_KEY, code);
      load();
    });
    clear(body).append(note('peach', 'tilt-l',
      el('span', { class: 'doodle' }, icon('key')),
      el('h2', {}, 'Einrichtungscode'),
      el('label', { for: 'setup-code' }, 'Der Server zeigt den Code beim Start in seiner Konsole an: in Pterodactyl unter „Konsole“, '
        + 'sonst im Terminal oder mit journalctl. Er gilt bis zum nächsten Neustart.'),
      form,
      error ? el('p', { class: 'error' }, error) : null));
    input.focus();
  }

  function render(s) {
    const discordReady = s.discord.configured;
    const admin = s.admin;
    const meIsAdmin = admin && s.me.logged_in && s.me.id === admin.id;
    clear(body).append(
      s.public_url_defaulted ? note('rose', 'tilt-r',
        el('h2', { class: 'row' }, icon('warning'), 'Adresse prüfen'),
        el('p', {}, `Es ist keine öffentliche Adresse eingestellt. Der Server nimmt deshalb ${s.public_url} an. `
          + 'Das reicht für einen Test auf diesem Rechner. Für alle anderen setze RT_PUBLIC_URL (oder --public-url) auf die Adresse aus der Browserzeile und starte neu.')) : null,
      discordStep(s),
      adminStep(s, discordReady, meIsAdmin),
      basicsStep(s, meIsAdmin));
  }

  function discordStep(s) {
    const d = s.discord;
    const content = [step(1, 'Discord-Anwendung', d.configured)];
    if (d.configured) {
      content.push(el('p', {}, `Verbunden mit der Anwendung ${d.client_id}.`,
        d.from_config ? ' Sie kommt aus der Serverkonfiguration.' : ''));
    }
    if (!d.from_config) {
      const id = el('input', { name: 'client_id', inputmode: 'numeric', maxlength: 20, required: true, autocomplete: 'off', value: d.client_id || '' });
      const secret = el('input', { name: 'client_secret', type: 'password', maxlength: 128, required: true, autocomplete: 'off' });
      const save = el('button', { class: 'primary', type: 'submit' }, icon('check'), 'Speichern');
      const form = el('form', { class: 'admin-form' },
        el('label', {}, 'Client ID', id), el('label', {}, 'Client Secret', secret), save);
      form.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        save.disabled = true;
        try {
          render(await post('api/setup/discord', { client_id: id.value, client_secret: secret.value }));
          toast('Discord-Anwendung gespeichert');
        } catch (e) { toast(e.message, { kind: 'error' }); }
        finally { save.disabled = false; }
      });
      const guide = el('ol', { class: 'setup-steps' },
        el('li', {}, 'Öffne das ', el('a', { href: 'https://discord.com/developers/applications', target: '_blank', rel: 'noopener' }, 'Discord Developer Portal'),
          ' und lege mit „New Application“ eine Anwendung an.'),
        el('li', {}, 'Unter OAuth2 → Redirects diese Adresse eintragen und speichern:', copyRow(d.redirect_url, 'Redirect-Adresse')),
        el('li', {}, 'Client ID und Client Secret (OAuth2 → „Reset Secret“) hier eintragen.'));
      content.push(d.configured ? el('details', {}, el('summary', {}, 'Andere Anwendung eintragen'), guide, form) : guide, d.configured ? null : form);
    } else {
      content.push(el('p', { class: 'small muted' }, 'Prüfe, dass im Developer Portal unter OAuth2 → Redirects diese Adresse steht:'),
        copyRow(d.redirect_url, 'Redirect-Adresse'));
    }
    return note('mint', 'tilt-l', ...content);
  }

  function adminStep(s, discordReady, meIsAdmin) {
    const content = [step(2, 'Admin festlegen', !!s.admin),
      el('p', {}, 'Der Admin verwaltet den Server unter /admin: wer Räume erstellen darf, Emotes, GIFs und Löschfristen.')];
    if (!discordReady) {
      content.push(el('p', { class: 'muted' }, 'Erst geht es mit der Discord-Anwendung weiter.'));
    } else if (s.admin) {
      content.push(el('div', { class: 'person' }, avatar({ name: s.admin.name || s.admin.id, avatar: s.admin.avatar }),
        el('div', {}, el('strong', {}, s.admin.name || 'Discord-Konto'), el('div', { class: 'small muted' }, s.admin.id))));
      if (s.me.logged_in && !meIsAdmin) {
        content.push(el('p', { class: 'small' }, `Du bist als ${s.me.name} angemeldet. Abschließen kann nur der Admin.`));
      }
    }
    if (discordReady && (!s.admin || (s.me.logged_in && !meIsAdmin))) {
      if (!s.me.logged_in) {
        content.push(el('a', { class: 'button primary discord', href: 'auth/login?next=setup' }, icon('discord'), 'Mit Discord anmelden'));
      } else {
        content.push(el('p', {}, el('button', { class: 'primary', onclick: async () => {
          try { render(await post('api/setup/admin')); } catch (e) { toast(e.message, { kind: 'error' }); }
        } }, icon('shield'), `${s.me.name} wird Admin`)));
      }
    }
    return note('peach', 'tilt-r', ...content);
  }

  function basicsStep(s, meIsAdmin) {
    const st = s.settings;
    const content = [step(3, 'Grundeinstellungen', false)];
    if (!meIsAdmin) {
      content.push(el('p', { class: 'muted' }, 'Sobald du als Admin angemeldet bist, geht es hier weiter.'));
      return note('green', 'tilt-l', ...content);
    }
    const radios = CREATION.map(([value, title, hint]) => el('label', { class: 'check top' },
      el('input', { type: 'radio', name: 'room_creation', value, checked: st.room_creation === value }),
      el('span', {}, title, el('small', { class: 'muted block' }, hint))));
    const number = (name, value, max, unit, hint) => el('label', {}, hint,
      el('span', { class: 'row' }, el('input', { type: 'number', name, min: 0, max, value, required: true }), unit));
    const appName = el('input', { name: 'app_name', maxlength: 40, autocomplete: 'off', value: st.app_name || '',
      placeholder: 'rusttogether' });
    const klipy = el('input', { name: 'klipy_key', maxlength: 100, autocomplete: 'off', spellcheck: false, value: st.klipy_key,
      placeholder: 'Optional' });
    const done = el('button', { class: 'primary big', type: 'submit' }, icon('check'), 'Einrichtung abschließen');
    const form = el('form', { class: 'admin-form' },
      el('label', {}, 'Name der Seite', appName,
        el('span', { class: 'small muted' }, 'Optional. Ersetzt „rusttogether“ im Logo, im Fenstertitel und im Footer.')),
      el('fieldset', { class: 'plain' }, el('legend', {}, 'Wer darf Räume erstellen?'), ...radios),
      number('cache_ttl_minutes', st.cache_ttl_minutes, s.limits.cache_ttl_minutes, 'Minuten',
        'Ungenutzte Videos löschen nach (0 = nie)'),
      number('room_idle_days', st.room_idle_days, s.limits.room_idle_days, 'Tagen', 'Leere Räume löschen nach (0 = nie)'),
      el('label', {}, 'KLIPY-Schlüssel für GIFs im Chat', klipy,
        el('span', { class: 'small muted' }, 'Leer lassen, wenn du keine GIFs möchtest. Lässt sich später unter Admin ändern.')),
      done);
    form.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      done.disabled = true;
      try {
        const res = await post('api/setup/finish', {
          room_creation: form.elements.room_creation.value,
          cache_ttl_minutes: form.elements.cache_ttl_minutes.valueAsNumber,
          room_idle_days: form.elements.room_idle_days.valueAsNumber,
          klipy_key: klipy.value.trim(),
          app_name: appName.value,
        });
        sessionStorage.removeItem(CODE_KEY);
        toast('Fertig eingerichtet');
        location.assign(res.url || './');
      } catch (e) {
        toast(e.message, { kind: 'error' });
        done.disabled = false;
      }
    });
    content.push(form, el('p', { class: 'small muted' }, 'Alles davon kannst du später unter Admin ändern.'));
    return note('green', 'tilt-l', ...content);
  }

  await load();
}
