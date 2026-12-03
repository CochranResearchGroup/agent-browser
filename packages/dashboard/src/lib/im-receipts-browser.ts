export function isImReceiptsGoogleProfile(profileId?: string | null): boolean {
  return !!profileId && /^im-receipts-google-[a-z0-9-]+$/.test(profileId);
}

function browserViewError(code: string | undefined): string {
  switch (code) {
    case 'google_remote_view_assignment_required':
      return 'This profile has no assigned Remote View desktop.';
    case 'google_remote_view_assignment_stale':
    case 'google_remote_view_target_stale':
      return 'The assigned Remote View desktop is inactive or has changed. Try Open browser again.';
    case 'google_remote_view_profile_idle':
      return 'This profile has no running browser.';
    case 'google_remote_view_owner_unverified':
    case 'google_remote_view_exact_window_unverified':
    case 'google_remote_view_exact_window_changed':
      return 'Im Receipts could not verify the browser window on its assigned desktop.';
    default:
      return 'The assigned Google browser view is unavailable.';
  }
}

/** A null result allows the ordinary launcher only for a definitively unenrolled profile. */
export async function requestImReceiptsBrowserView(
  profileId: string,
  request: typeof fetch = fetch,
): Promise<string | null> {
  if (!isImReceiptsGoogleProfile(profileId)) return null;
  const response = await request('/api/service/im-receipts/live-view', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ profileId }),
    signal: AbortSignal.timeout(40000),
    redirect: 'error',
  });
  const result = await response.json() as { success?: boolean; data?: { url?: string }; error?: string };
  if (response.status === 409 && result.success === false && result.error === 'google_browser_profile_not_enrolled') {
    return null;
  }
  if (!response.ok || result.success !== true || typeof result.data?.url !== 'string') {
    throw new Error(browserViewError(result.error));
  }
  const viewer = new URL(result.data.url);
  if (viewer.protocol !== 'https:' || viewer.username || viewer.password || viewer.search || viewer.hash ||
      !/^\/view\/[a-z0-9-]+$/i.test(viewer.pathname)) {
    throw new Error('The Remote View address is invalid.');
  }
  return viewer.href;
}
