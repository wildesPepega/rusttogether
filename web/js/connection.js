import { api } from './api.js';
import { updatePage } from './update.js';

export function requestSignal(signal, ms) {
  if (!AbortSignal.timeout) return signal;
  const timeout = AbortSignal.timeout(ms);
  return AbortSignal.any ? AbortSignal.any([signal, timeout]) : timeout;
}

// Outside a room there is no socket to signal a restart. A proxy may serve
// an HTML maintenance page with status 200, so check the response body too.
async function serverAvailable(signal) {
  try {
    const response = await fetch('healthz', { cache: 'no-store', signal });
    if (!response.ok || (await response.text()).trim() !== 'ok') return false;
    updatePage(response.headers.get('x-app-build'));
    return true;
  } catch {
    return false;
  }
}

export function monitorServer(signal, setUnavailable) {
  let timer;
  let probe;
  let socketActive = false;
  let recovery;
  let resume;

  function stop() {
    clearTimeout(timer);
    probe?.abort();
    probe = null;
  }

  function update(lost) {
    if (Boolean(recovery) === lost) return;
    if (lost) {
      recovery = new Promise((resolve) => { resume = resolve; });
    } else {
      resume();
      recovery = resume = null;
    }
    setUnavailable(lost);
  }

  function schedule() {
    timer = setTimeout(check, recovery ? 2000 : 5000);
  }

  async function check() {
    if (signal.aborted || socketActive || probe) return;
    clearTimeout(timer);
    const controller = new AbortController();
    probe = controller;
    const available = await serverAvailable(requestSignal(controller.signal, 4000));
    if (probe !== controller) return;
    probe = null;
    update(!available);
    schedule();
  }

  signal.addEventListener('abort', () => { stop(); resume?.(); }, { once: true });
  window.addEventListener('online', check, { signal });
  window.addEventListener('offline', check, { signal });
  document.addEventListener('visibilitychange', () => { if (!document.hidden) check(); }, { signal });
  schedule();

  return {
    // Only the room's welcome message confirms a successful rejoin.
    socket(connected) {
      if (signal.aborted) return;
      stop();
      socketActive = connected !== null;
      update(connected === false);
      if (!socketActive) schedule();
    },
    // Retry an initial read after an outage, never replay a form submission.
    async read(path) {
      for (;;) {
        try {
          return await api(path, { signal: requestSignal(signal, 8000) });
        } catch (error) {
          if (signal.aborted || (error.status && error.status < 500)) throw error;
          if (!recovery) {
            stop();
            await check();
          }
          if (!recovery) throw error;
          await recovery;
          if (signal.aborted) throw error;
        }
      }
    },
  };
}
