// "Datenschutz": what this page sends where. Shown from the footer and the GIF picker.
import { el, closeDialog, animateEscape } from './api.js';
import { icon } from './icons.js';

function section(title, ...lines) {
  return [el('h3', {}, title), el('ul', {}, lines.map((l) => el('li', {}, l)))];
}

export function openPrivacy() {
  const close = el('button', { class: 'primary', onclick: () => closeDialog(d) }, icon('check'), 'Verstanden');
  const d = el('dialog', { class: 'privacy', 'aria-labelledby': 'privacy-title' },
    el('h2', { id: 'privacy-title' }, icon('info'), ' Datenschutz'),
    ...section('Dieser Server',
      'Im Raum: dein Name, deine Chat-Nachrichten und eine zufällige Browser-ID. Die ID erkennt dich wieder, wenn du neu lädst, und hält gebannte Leute draußen.',
      'Chat und Raum-Log liegen nur im Arbeitsspeicher und verschwinden beim Neustart. Je nach Einstellung schreibt der Server den Chat zusätzlich in sein Protokoll.',
      'Mit Discord-Login: Discord-ID, Anzeigename, Profilbild und die Sitzung.',
      'Räume ohne Login: ein Cookie (rt_guest) merkt sich, dass der Raum dir gehört.',
      'Bei einem Bann: Name, Grund, Browser-ID und, falls angemeldet, Discord-ID, bis der Bann aufgehoben oder der Raum gelöscht wird.',
      'Deine IP-Adresse nutzt der Server nur kurz im Arbeitsspeicher gegen Missbrauch, etwa gegen das Raten von Passwörtern und Joincodes.'),
    ...section('YouTube, SponsorBlock, 7TV und Jellyfin',
      'Videos, Vorschaubilder, Untertitel, Emotes und SponsorBlock-Daten holt dieser Server und gibt sie an dich weiter. '
      + 'Das gilt auch für Videos von einem Jellyfin-Server, den der Admin verbunden hat. Diese Dienste sehen deine IP-Adresse nicht.'),
    ...section('GIFs über KLIPY',
      'Wenn GIFs aktiviert sind, spricht dein Browser direkt mit KLIPY (api.klipy.com und static.klipy.com). KLIPY erlaubt keinen Umweg über unseren Server.',
      'Beim Suchen sieht KLIPY deine IP-Adresse, deinen Browser, deine Suchbegriffe und eine zufällige ID, die nur für KLIPY gedacht ist.',
      'GIFs im Chat lädt jeder Browser im Raum direkt bei KLIPY. KLIPY sieht dann auch die IP-Adressen der anderen.',
      'Für diese Daten gilt die Datenschutzerklärung von KLIPY.'),
    ...section('Discord',
      'Beim Login leitet dich die Seite zu Discord weiter. Dort gilt die Datenschutzerklärung von Discord.'),
    el('div', { class: 'row end' }, close));
  d.addEventListener('click', (e) => { if (e.target === d) closeDialog(d); });
  d.addEventListener('close', () => d.remove());
  animateEscape(d);
  document.body.append(d);
  d.showModal();
  close.focus();
}
