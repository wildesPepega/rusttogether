// The server was updated while this page was open: load the new page, once.
const KEY = 'rt_reloaded_for';

/**
 * `build`: what the server runs now. Returns whether the page is about to reload. All scripts and styles have
 * the build in their address, so only the page itself has to be replaced in the browser's cache.
 */
export function updatePage(build) {
  if (!build) return false;
  const mine = document.querySelector('meta[name="app-build"]')?.content;
  // once per build: a proxy that keeps serving the old page must not cause an endless loop
  if (!mine || build === mine || sessionStorage.getItem(KEY) === build) return false;
  sessionStorage.setItem(KEY, build);
  const signal = AbortSignal.timeout ? AbortSignal.timeout(5000) : undefined;
  fetch(location.href, { cache: 'reload', signal }).catch(() => {}).then(() => location.reload());
  return true;
}
