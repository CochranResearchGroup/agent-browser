// Read only the visible Canva surface. Each result describes one observation,
// never an authorization decision or a completed provider request.
export function inspectCanvaAccess({account, team, title, designId}) {
  if (location.origin !== 'https://www.canva.com') return 'origin_mismatch';
  if (![account, team, title, designId].every(x => typeof x === 'string' && x.trim())) {
    return 'identity_required';
  }
  const visible = selector => [...document.querySelectorAll(selector)].filter(el =>
    el.getClientRects().length && getComputedStyle(el).visibility === 'visible' &&
    !el.closest('[aria-hidden="true"]'));
  const lines = el => el.innerText.split('\n').map(line => line.trim()).filter(Boolean);
  const items = visible('[role="menuitem"]');
  const accounts = items.filter(item => lines(item).some(line => line.includes('@')));
  const teams = items.filter(item => item.querySelector('[aria-label="Number of team members"]'));
  if (accounts.length || teams.length) {
    if (accounts.length !== 1 || teams.length !== 1) return 'identity_ambiguous';
    if (!lines(accounts[0]).includes(account)) return 'account_mismatch';
    return lines(teams[0]).includes(team) ? 'sole_team' : 'workspace_mismatch';
  }
  const links = visible('a[href]').filter(link =>
    (link.getAttribute('aria-label') || link.innerText).trim() === title);
  if (!links.length) return 'unverified';
  const matches = links.filter(link => {
    const url = new URL(link.href);
    return url.origin === location.origin && url.pathname === '/design/editor/shell' &&
      url.searchParams.getAll('designId').length === 1 &&
      url.searchParams.get('designId') === designId;
  });
  return matches.length === 1 ? 'design_matched' : 'design_mismatch';
}

// Playwright observation only. The caller retains the original task's page
// and the exact popup from that attempt. Never navigate or retry a callback.
export async function inspectCanvaReturn(original, returned) {
  if (original.isClosed()) return 'opener_closed';
  if (returned.isClosed()) return 'return_closed';
  if (returned !== original) {
    const opener = await returned.opener();
    if (original.isClosed()) return 'opener_closed';
    if (returned.isClosed()) return 'return_closed';
    if (opener !== original) return 'unowned_return';
  }
  const origin = new URL(returned.url()).origin;
  if (origin === 'https://accounts.google.com') return 'provider_pending';
  return origin === 'https://www.canva.com' ? 'check_application' : 'origin_mismatch';
}
