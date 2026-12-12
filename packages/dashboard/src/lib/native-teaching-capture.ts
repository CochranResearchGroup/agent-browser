/** Operate the existing same-origin Remote View recorder. Its native mixer and
 * recorder retain the only microphone stream, video encoder and upload queue. */
export interface TeachingSelection {
  tabId: string;
  site?: string | null;
  desktopId: string;
  windowPid?: number | null;
  slot?: number;
  generation?: number;
}
export interface TeachingDraft extends TeachingSelection {
  draftId: string;
  taskId: string;
}
type Transport = (input: Record<string, unknown>) => Promise<TeachingDraft>;
type Captured = { recordingId: string; narrated: boolean };
const micChoice = '[data-source-kind="client_input"]';
const manifestPath = /^\/api\/v1\/recordings\/([a-f0-9]{32})\/manifest\.json$/;
function control<T extends Element>(doc: ParentNode, selector: string, message: string): T {
  const element = doc.querySelector<T>(selector);
  if (!element) throw Error(message);
  return element;
}

/** Wait only while Teach is starting or saving. Ordinary viewing does no extra work. */
function observe<T>(doc: Document, read: () => T | undefined, timeout: number, message: string): Promise<T> {
  return new Promise((resolve, reject) => {
    const done = () => { observer.disconnect(); clearTimeout(timer); };
    const check = () => {
      try {
        const value = read();
        if (value !== undefined) { done(); resolve(value); }
      } catch (error) { done(); reject(error); }
    };
    const observer = new MutationObserver(check);
    const timer = setTimeout(() => { done(); reject(Error(message)); }, timeout);
    observer.observe(doc.body, { attributes: true, childList: true, subtree: true, characterData: true });
    check();
  });
}

function change(field: HTMLSelectElement | HTMLInputElement) {
  field.dispatchEvent(new Event("change", { bubbles: true }));
}
function choose(field: HTMLInputElement, checked: boolean) {
  if (field.checked !== checked) { field.checked = checked; change(field); }
}
function nativeButton(container: ParentNode, label: string) {
  return [...container.querySelectorAll<HTMLButtonElement>("button")].find(button => button.textContent?.trim() === label);
}

export class TeachingMicrophoneError extends Error {}

async function prepareMic(doc: Document, retry: boolean) {
  let requestedSetup: HTMLButtonElement | undefined;
  let reloaded = false;
  const row = await observe(doc, () => {
    const sources = [...doc.querySelectorAll<HTMLElement>(micChoice)]
      .filter(source => source.querySelector(".audio-local-device select"));
    const selected = sources.find(source => source.querySelector<HTMLInputElement>('input[aria-label^="Recording ·"]')?.checked);
    const previous = sources.find(source => source.querySelector<HTMLSelectElement>(".audio-local-device select")?.value);
    const row = selected ?? previous ?? sources[0];
    if (row) return row;
    const setup = nativeButton(doc, "Set up microphone recording");
    const recovery = doc.querySelector('section[aria-label="Audio setup"]');
    const reload = recovery && nativeButton(recovery, "Retry audio setup");
    const detail = recovery?.querySelector('[role="status"]')?.textContent ?? "";
    if (requestedSetup && setup === requestedSetup && reload && !reload.disabled)
      throw Error(detail || "Remote View could not configure microphone recording.");
    if ((!setup || setup.disabled) && reload && !reload.disabled && retry && !reloaded) {
      reloaded = true;
      reload.click();
      return;
    }
    if (!setup && /not configured for your account|unavailable|busy|sign-in expired/i.test(detail))
      throw Error(detail);
    if (setup && !setup.disabled && setup !== requestedSetup) {
      requestedSetup = setup;
      setup.click();
    }
  }, 12000, "Microphone setup is unavailable on this desktop.");
  const muted = row.querySelector<HTMLInputElement>("input[data-mix-muted]");
  const gain = row.querySelector<HTMLInputElement>("input[data-mix-gain]");
  if (muted?.checked || (gain && Number(gain.value) === 0))
    throw Error("Unmute the microphone and raise its gain in Remote View, then retry.");
  const device = control<HTMLSelectElement>(row, ".audio-local-device select", "Remote View has no local microphone input.");
  const permission = row.querySelector<HTMLButtonElement>(".audio-local-device button");
  if (!device.value) {
    if (permission && !permission.hidden) {
      // The native permission control checks Remote View policy before prompting.
      permission.click();
      await observe(doc, () => {
        if (permission.hidden || device.options.length > 1) return true;
        if (!permission.disabled) throw Error("Microphone access was declined or is unavailable.");
      }, 120000, "Microphone permission was not received.");
    }
    if (!device.value) {
      const devices = await doc.defaultView!.navigator.mediaDevices.enumerateDevices();
      const defaultInput = devices.find(item => item.kind === "audioinput" && item.deviceId === "default");
      const choices = [...device.options].filter(option => option.value);
      const preferred = defaultInput?.groupId && devices.find(item => item.kind === "audioinput"
        && item.groupId === defaultInput.groupId && choices.some(option => option.value === item.deviceId));
      // Browsers without a default alias enumerate their default capture device first.
      const value = preferred ? preferred.deviceId : choices[0]?.value;
      if (!value) throw Error("No microphone is available. Connect a microphone or record screen only.");
      device.value = value; change(device);
    }
  }
  return row;
}

export function teachingViewer(frame: HTMLIFrameElement | null, selection: TeachingSelection) {
  const doc = frame?.contentDocument;
  if (!doc || frame?.dataset.nativeViewerState !== "ready" || doc.body?.id !== "viewer")
    throw Error("Wait for the selected desktop to connect, then retry Teach.");
  if (frame.dataset.desktopId !== selection.desktopId) throw Error("The selected desktop is still opening. Retry Teach when it appears.");
  const viewerWindow = doc.defaultView!;
  const {slot, generation} = doc.body.dataset;
  if (!Number.isSafeInteger(Number(slot)) || Number(slot) <= 0 || !Number.isSafeInteger(Number(generation)) || Number(generation) <= 0 ||
      (selection.slot && selection.slot !== Number(slot)) || (selection.generation && selection.generation !== Number(generation)))
    throw Error("The selected desktop changed. Select its tab again.");
  const button = control<HTMLButtonElement>(doc, "#record-viewer", "This desktop has no recorder.");
  const status = control<HTMLElement>(doc, ".recording-result", "The native recorder has no status.");
  let restore: Array<() => void> = [];
  let mic: HTMLInputElement | null = null;
  let oldManifest: string | null = null;
  let captured: Captured | null = null;
  let started = false;
  function restoreSettings() { for (const apply of restore.splice(0).reverse()) apply(); }
  function setCheck(field: HTMLInputElement, value: boolean) {
    if (field.checked === value) return;
    const previous = field.checked;
    restore.push(() => choose(field, previous));
    choose(field, value);
  }
  function nativeState() { return button.getAttribute("aria-label"); }
  function manifestId() {
    const link = status.querySelector<HTMLAnchorElement>('a[aria-label="Download recording manifest"]');
    return link?.href ? manifestPath.exec(new URL(link.href).pathname)?.[1] ?? null : null;
  }
  return {
    slot: Number(slot), generation: Number(generation),
    async start(narrated: boolean, retryMicrophone = false) {
      if (nativeState() !== "Record" || button.disabled) throw Error("The native recorder is busy. Finish the current recording first.");
      try {
        const row = narrated ? await prepareMic(doc, retryMicrophone) : null;
        const mode = control<HTMLSelectElement>(doc, 'select[aria-label="Recording mode"]', "Recording mode is unavailable.");
        const previousMode = mode.value;
        if (previousMode !== "video") { mode.value = "video"; change(mode); restore.push(() => { mode.value = previousMode; change(mode); }); }
        const source = row && control<HTMLInputElement>(row, 'input[aria-label^="Recording ·"]', "Microphone recording is unavailable.");
        if (source?.disabled) throw Error("Microphone recording is unavailable.");
        for (const choice of doc.querySelectorAll<HTMLInputElement>('input[aria-label^="Recording ·"]'))
          setCheck(choice, choice === source);
        const retain = doc.querySelector<HTMLInputElement>('input[aria-label="Retain isolated sources"]');
        if (retain) setCheck(retain, false);
        // The standalone recording panel has a soundtrack selector. Silence it
        // when screen-only is selected, including before a shared mixer exists.
        const soundtrack = doc.querySelector<HTMLSelectElement>('select[aria-label="Recording soundtrack"]');
        if (!narrated && soundtrack && soundtrack.value) {
          const previous = soundtrack.value; soundtrack.value = ""; change(soundtrack);
          restore.push(() => { soundtrack.value = previous; change(soundtrack); });
        }
        mic = source;
        oldManifest = manifestId();
        button.click();
        await observe(doc, () => {
          if (nativeState() === "Stop recording") {
            if (narrated && !status.title.includes("selected audio")) throw Error("Remote View did not confirm narration.");
            return true;
          }
          if (nativeState() === "Record") throw Error(status.title || "Remote View could not start recording.");
        }, 90000, "Remote View did not confirm recording startup.");
        started = true;
      } catch (error) {
        if (nativeState() === "Cancel recording startup" || nativeState() === "Stop recording") button.click();
        restoreSettings();
        if (narrated) throw new TeachingMicrophoneError(error instanceof Error ? error.message : "Microphone recording could not start.");
        throw error;
      }
    },
    async mute(muted: boolean) {
      if (!mic || !started || nativeState() !== "Stop recording") throw Error("The microphone recording has stopped.");
      // Change only the Recording selection. The independent Desktop apps
      // selection and its mute/gain must stay under the operator's control.
      choose(mic, !muted);
    },
    async finish(narrated: boolean): Promise<Captured> {
      if (captured) return captured;
      if (started && nativeState() === "Stop recording") button.click();
      const recordingId = await observe(doc, () => {
        const id = manifestId();
        if (id && id !== oldManifest) {
          // Native Remote View finalizes the container before its asynchronous
          // video/audio export. Its links become usable as soon as hashes exist.
          const exports = [...status.querySelectorAll<HTMLAnchorElement>('a[aria-label="Download recording video"], a[aria-label="Download recording audio"]')];
          if (exports.some(link => link.getAttribute("aria-disabled") === "true")) {
            if (status.textContent?.includes("could not be prepared")) throw Error("Remote View could not prepare the recording downloads.");
            return;
          }
          return id;
        }
        if (nativeState() === "Record" && status.title && !id) throw Error(status.title);
      }, 120000, "Remote View is still finalizing the recording. Retry saving.");
      started = false; restoreSettings();
      captured = {recordingId, narrated};
      return captured;
    },
    async attach(draft: TeachingDraft, captured: Captured, transport: Transport) {
      const base = '/api/v1/recordings/' + captured.recordingId;
      async function request(action: string, data: Record<string,unknown>) {
        const response = await viewerWindow.fetch(base + action, {method: "POST", credentials:"same-origin", redirect:"error",
          headers:{"Content-Type":"application/json"}, body:JSON.stringify(data)});
        if (!response.ok) throw Error("Remote View could not attach this recording. Retry saving it.");
        return response.json();
      }
      await request("/context", {application:"agent-browser",taskId:draft.taskId,sessionId:draft.draftId});
      const grant = await request("/grant", {lifetimeSeconds:3600});
      return transport({operation:"attach_capture", draftId:draft.draftId, ...captured, accessToken:grant.accessToken});
    },
    status,
    active: () => nativeState() === "Stop recording",
  };
}
