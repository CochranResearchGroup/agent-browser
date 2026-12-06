import { dashboardConfirmationFailure, dashboardResponseFailureError } from "./response-failure.ts";

export function isImReceiptsGoogleProfile(profileId?: string | null): boolean {
  return !!profileId && /^im-receipts-google-[a-z0-9-]+$/.test(profileId);
}

export function imReceiptsBrowserViewError(code: string | undefined): string {
  switch (code) {
    case "google_remote_view_control_owner_unverified":
      return "Take control requires a verified running automation browser.";
    case "google_remote_view_control_profile_busy":
      return "The selected profile is busy with another owner.";
    case "google_remote_view_control_unconfirmed":
      return "Im Receipts could not confirm the handoff. Check the selected browser before retrying.";
    case "google_remote_view_control_refused":
    case "google_remote_view_control_unavailable":
      return "Im Receipts could not transfer control of the selected browser.";
    case "google_browser_profile_not_enrolled":
      return "This profile is outside Im Receipts enrollment.";
    case "google_remote_view_assignment_required":
      return "This profile has no assigned Remote View desktop.";
    case "google_remote_view_assignment_stale":
    case "google_remote_view_target_stale":
      return "The assigned Remote View desktop is inactive or has changed. Try Open browser again.";
    case "im_receipts_browser_open_timeout":
      return "Im Receipts did not finish opening the assigned browser in time.";
    case "google_remote_view_profile_idle":
      return "This profile has no running browser.";
    case "google_remote_view_profile_busy":
      return "This profile is in use. Try Open browser again when the operation finishes.";
    case "google_remote_view_desktop_busy":
      return "Another window is open on this profile's assigned desktop.";
    case "google_remote_view_idle_start_binding_required":
    case "google_remote_view_idle_start_binding_invalid":
    case "google_remote_view_idle_start_profile_mismatch":
      return "Im Receipts could not resolve this profile's startup configuration.";
    case "google_remote_view_idle_start_cleanup_unverified":
      return "Im Receipts could not verify that the failed startup browser closed.";
    case "google_remote_view_sign_in_grant_unverified":
      return "Im Receipts could not confirm the previous Remote View sign-in grant ended.";
    case "google_remote_view_idle_start_owner_unverified":
      return "Im Receipts could not verify the browser it started.";
    case "google_remote_view_owner_unverified":
    case "google_remote_view_exact_window_unverified":
    case "google_remote_view_exact_window_changed":
      return "Im Receipts could not verify the browser window on its assigned desktop.";
    default:
      return "The assigned Google browser view is unavailable.";
  }
}

export function imReceiptsViewerHref(value: string): string | null {
  let viewer: URL;
  try {
    viewer = new URL(value);
  } catch {
    return null;
  }
  if (viewer.protocol !== 'https:' || viewer.username || viewer.password || viewer.search || viewer.hash ||
      !/^\/view\/[a-z0-9-]{1,128}$/i.test(viewer.pathname)) return null;
  return viewer.href;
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
    // Keep the browser deadline outside the stable ingress deadline of 80s.
    signal: AbortSignal.timeout(85000),
    redirect: 'error',
  });
  const result = await response.json() as { success?: boolean; data?: { url?: string }; error?: string; code?: string };
  if (response.status === 409 && result.success === false && result.error === 'google_browser_profile_not_enrolled') {
    return null;
  }
  if (!response.ok || result.success !== true || typeof result.data?.url !== 'string') {
    throw dashboardResponseFailureError(
      { ...result, code: result.code ?? result.error, error: imReceiptsBrowserViewError(result.error) },
      "dashboard_workspace_owner_failure",
    );
  }
  const viewer = imReceiptsViewerHref(result.data.url);
  if (!viewer) {
    throw dashboardConfirmationFailure(
      { ...result, error: "The Remote View address is invalid." },
      "native_handoff_url_invalid",
    );
  }
  return viewer;
}
