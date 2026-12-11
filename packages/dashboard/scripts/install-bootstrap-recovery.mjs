import {readdir, readFile, writeFile} from 'node:fs/promises';

// Install before Next's async scripts so even an immediate cached error is observable.
function recoverWorkspaceBootstrap() {
  // Start the ordinary same-origin session read while the workspace scripts load.
  const deadline = AbortSignal.timeout(5000);
  window.agentBrowserInitialAuth = fetch('/api/dashboard-auth/status', {
    cache: 'no-store', credentials: 'same-origin', redirect: 'manual', signal: deadline,
  }).catch(() => null);
  if (location.pathname === '/' && document.visibilityState === 'visible') {
    const rail = window.agentBrowserInitialAuth.then(async response => {
      if (!response?.ok || !(await response.clone().json()).authenticated) return null;
      if (document.visibilityState !== 'visible') return null;
      return fetch('/api/service/status?projection=rail', {
        credentials: 'same-origin', cache: 'no-store', signal: AbortSignal.timeout(8000),
      });
    }).catch(() => null);
    window.agentBrowserInitialRail = rail;
    rail.then(() => setTimeout(() => {
      if (window.agentBrowserInitialRail === rail) delete window.agentBrowserInitialRail;
    }, 1000));
  }
  deadline.addEventListener('abort', () => { delete window.agentBrowserInitialAuth; }, {once: true});
  let failed = false;
  const marker = 'agentBrowserBootstrapRetry';
  function onError(event) {
    const script = event.target;
    if (failed || !(script instanceof HTMLScriptElement) || !script.src) return;
    const url = new URL(script.src);
    if (url.origin !== location.origin || !url.pathname.startsWith('/_next/static/chunks/')) return;
    failed = true;
    if (!history.state?.[marker]) {
      history.replaceState({...history.state, [marker]: true}, '');
      location.reload();
      return;
    }
    function showRecovery() {
      const panel = document.querySelector('.dashboard-login-panel');
      const message = panel?.querySelector('p');
      if (!message) return false;
      panel.parentElement.setAttribute('aria-busy', 'false');
      message.textContent = 'A dashboard file could not be loaded.';
      const retry = document.createElement('button');
      retry.textContent = 'Reload dashboard';
      retry.onclick = () => location.reload();
      panel.append(retry);
      return true;
    }
    if (!showRecovery()) {
      const observer = new MutationObserver(() => {
        if (showRecovery()) observer.disconnect();
      });
      observer.observe(document.documentElement, { childList: true, subtree: true });
    }
  }
  window.addEventListener('error', onError, true);
  window.addEventListener('workspace-hydrated', () => {
    window.removeEventListener('error', onError, true);
    if (history.state?.[marker]) {
      const state = {...history.state};
      delete state[marker];
      history.replaceState(state, '');
    }
  }, {once:true});
}

const output = new URL('../out/', import.meta.url);
const bootstrap = '<script>(' + recoverWorkspaceBootstrap.toString() + ')()</script>';
let workspaces = 0;
for (const name of await readdir(output)) {
  if (!name.endsWith('.html')) continue;
  const file = new URL(name, output);
  const html = await readFile(file, 'utf8');
  if (!html.includes('class="dashboard-login-panel"')) continue;
  if (!html.includes('<head>')) throw new Error('Dashboard export is missing its document head');
  await writeFile(file, html.replace('<head>', () => '<head>' + bootstrap));
  workspaces++;
}
if (!workspaces) throw new Error('Export contains no workspace pages');
