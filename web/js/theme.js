// The switch between light and dark. js/theme-init.js applies the choice on the next page load.
import { el } from './api.js';
import { icon } from './icons.js';

export const isDark = () => document.documentElement.dataset.theme === 'dark';

/** Shows the moon in light mode and the sun in dark mode (app.css). */
export function themeSwitch() {
  const label = 'Zwischen hell und dunkel wechseln';
  return el('button', { class: 'footer-icon ghost footer-button theme-switch', type: 'button', title: label, 'aria-label': label, onclick: () => {
    const theme = isDark() ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    try { localStorage.setItem('rt_theme', theme); } catch { /* storage blocked: lasts until the reload */ }
  } }, icon('moon'), icon('sun'));
}
