import {ChevronDown} from 'lucide-react';
import type {BrowserBuildEvidence} from './browser-build-picker';

export function browserProduct(build: BrowserBuildEvidence) {
  return build.product ?? build.family ?? build.name ?? 'browser';
}

export function browserProductName(build: BrowserBuildEvidence) {
  const product = browserProduct(build);
  return ({chrome: 'Google Chrome', chromium: 'Chromium', chromiumQ: 'ChromiumQ', brave: 'Brave'} as Record<string, string>)[product] ?? build.name ?? 'Browser';
}

/** The picker and build review use the same installed product identity. */
export function BrowserBrandIcon({build}: {build: BrowserBuildEvidence}) {
  const product = browserProduct(build);
  if (product === 'brave') return <img alt="" width={24} height={24} src="/browsers/brave.svg"/>;
  const chrome = product === 'chrome';
  return <svg aria-hidden="true" width="24" height="24" viewBox="0 0 24 24">
    <path fill={chrome ? '#ea4335' : '#77a3d6'} d="M2 6a11.55 11.55 0 0 1 20 0H12a6 6 0 0 0-5.2 9z"/>
    <path fill={chrome ? '#fbbc04' : '#a1c4ec'} d="M22 6a11.55 11.55 0 0 1-10 17.3l5-8.6A6 6 0 0 0 12 6z"/>
    <path fill={chrome ? '#34a853' : '#4773a5'} d="M12 23.3A11.55 11.55 0 0 1 2 6l5 8.7a6 6 0 0 0 10 0z"/>
    <circle cx="12" cy="12" r="5" fill={chrome ? '#4285f4' : '#2672bb'} stroke="white" strokeWidth="1"/>
  </svg>;
}

export function InstalledBrowserPicker({builds, disabled, onChoose}: {
  builds: BrowserBuildEvidence[]; disabled: (build: BrowserBuildEvidence) => boolean; onChoose: (build: BrowserBuildEvidence) => void;
}) {
  const groups = new Map<string, BrowserBuildEvidence[]>();
  for (const build of builds) {
    if (!build.available || build.nativeBinary === false || !build.selection?.expectedSha256) continue;
    const key = browserProduct(build);
    const group = groups.get(key) ?? [];
    if (!group.some(other => other.selection.expectedSha256 === build.selection.expectedSha256)) group.push(build);
    groups.set(key, group);
  }
  function launchButton(build: BrowserBuildEvidence, alternate: boolean) {
    const name = browserProductName(build);
    return <button type="button" key={build.id} disabled={disabled(build)} onClick={() => onChoose(build)}
      aria-label={alternate ? `Open ${name} ${build.version ?? 'alternate build'}` : `Open ${name}`}
      title={`Open ${name} with the selected profile and connection mode`}>
      <BrowserBrandIcon build={build}/><span>{name}</span>{build.version && <small>{build.version}</small>}
    </button>;
  }
  return <div role="group" aria-label="Installed browsers" className="installed-browser-picker">
    {[...groups].sort(([a],[b]) => a.localeCompare(b)).map(([key, group]) => {
      group.sort((a,b) => (b.version ?? '').localeCompare(a.version ?? '', undefined, {numeric: true}));
      const [first,...others] = group;
      return <div key={key}>{launchButton(first, false)}{others.length > 0 && <details><summary><ChevronDown size={14} aria-hidden="true"/>Other {browserProductName(first)} builds</summary>{others.map(build => launchButton(build, true))}</details>}</div>;
    })}
  </div>;
}
