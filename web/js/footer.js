// Page footer: name of the site, privacy notice and a link to the source code.
import { appName, appVersion, el } from './api.js';
import { icon } from './icons.js';
import { openPrivacy } from './privacy.js';
import { eventSwitch } from './party.js';
import { themeSwitch } from './theme.js';

export const REPO_URL = 'https://github.com/wildesPepega/rusttogether';

/** `compact`: one slim line without the tagline, under the room's side panel. */
export function footer({ compact = false } = {}) {
  return el('footer', { class: compact ? 'footer compact' : 'footer' },
    compact ? null : el('p', {}, el('span', { class: 'app-name' }, appName()), ' · YouTube zusammen schauen'),
    el('span', { class: 'sticker' }, 'BETA'),
    el('p', { class: 'row footer-links' },
      el('button', { class: 'link', type: 'button', onclick: openPrivacy }, 'Datenschutz'),
      el('a', { class: 'footer-icon', href: REPO_URL, target: '_blank', rel: 'noopener', title: 'Quellcode auf GitHub',
        'aria-label': 'Quellcode auf GitHub' }, icon('github')),
      themeSwitch(),
      eventSwitch(),
      el('span', { class: 'version', title: 'Version' }, `v${appVersion()}`)));
}
