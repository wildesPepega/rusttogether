// Runs before the first paint (a classic script in the head), so that the page does not flash in the
// wrong colors: the visitor's choice, or the device's setting as long as there is none.
(() => {
  const dark = matchMedia('(prefers-color-scheme: dark)');
  const apply = () => {
    let chosen = null;
    try { chosen = localStorage.getItem('rt_theme'); } catch { /* storage blocked */ }
    document.documentElement.dataset.theme = chosen === 'dark' || chosen === 'light' ? chosen : dark.matches ? 'dark' : 'light';
  };
  apply();
  dark.addEventListener('change', apply);
  // switched in another tab
  addEventListener('storage', (ev) => { if (ev.key === 'rt_theme' || ev.key === null) apply(); });
})();
