'use client';

import { useState } from 'react';
import { Button } from '@/components/ui/button';
import { selectReteach } from '@/lib/taught-guide-selection';
import type { SiteGuidesTransport } from '@/lib/workspace-siteguides';

interface Step { action: string; expectedResult: string }
interface Guide { guideId: string; revision: number; name: string; goal: string; allowedOrigins: string[]; steps: Step[] }

export function TaughtGuideEditor({ draftId, transport, onChange }: {
  draftId: string; transport: SiteGuidesTransport; onChange(): void;
}) {
  const [guide, setGuide] = useState<Guide | null>(null);
  const [needsSite,setNeedsSite] = useState(false);
  const [history, setHistory] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  async function request(operation: string, extra: Record<string, unknown> = {}) {
    setBusy(true); setMessage('');
    try {
      const result = await transport({ operation, draftId, expectedRevision: guide?.revision, ...extra });
      setGuide(result.guide);setNeedsSite(!result.guide.allowedOrigins.length);
      if (result.history) setHistory(result.history);
      else { setHistory(prior => [result.guide.revision, ...prior]); onChange(); }
    } catch (error) { setMessage(error instanceof Error ? error.message : 'Reopen the current revision and try again.'); }
    finally { setBusy(false); }
  }
  function step(index: number, field: keyof Step, value: string) {
    if (guide) setGuide({ ...guide, steps: guide.steps.map((item, i) => i === index ? { ...item, [field]: value } : item) });
  }
  return <div className="space-y-2">
    <Button size="sm" disabled={busy} onClick={() => void request('inspect_taught')}>{guide ? 'Reload working revision' : 'Inspect instructions'}</Button>
    {guide && <div className="space-y-2">
      <p>Working revision {guide.revision}</p>
      <label className="block">Name<input className="block w-full border" value={guide.name} onChange={e => setGuide({ ...guide, name: e.target.value })} /></label>
      {needsSite && <label className="block">Website URL<input className="block w-full border" type="url" value={guide.allowedOrigins[0] || ''} onChange={e => setGuide({ ...guide, allowedOrigins: [e.target.value] })} /></label>}
      <label className="block">Task<input className="block w-full border" value={guide.goal} onChange={e => setGuide({ ...guide, goal: e.target.value })} /></label>
      <ol className="space-y-2">{guide.steps.map((item, i) => <li key={i}>
        <label className="block">Step {i + 1}<textarea aria-label={`Step ${i + 1}`} className="block w-full border" value={item.action} onChange={e => step(i, 'action', e.target.value)} /></label>
        <label className="block">Expected result<input className="block w-full border" value={item.expectedResult} onChange={e => step(i, 'expectedResult', e.target.value)} /></label>
        {guide.steps.length > 1 && <Button size="sm" onClick={() => setGuide({ ...guide, steps: guide.steps.filter((_, index) => index !== i) })}>Remove step {i + 1}</Button>}
      </li>)}</ol>
      <Button size="sm" onClick={() => setGuide({ ...guide, steps: [...guide.steps, { action: '', expectedResult: '' }] })}>Add step</Button>
      <Button size="sm" disabled={busy || !guide.name.trim() || !guide.goal.trim() || guide.steps.some(s => !s.action.trim() || !s.expectedResult.trim())} onClick={() => void request('correct_taught', { guide })}>Save corrections</Button>
      {guide.allowedOrigins[0] && <Button size="sm" onClick={() => {
        selectReteach({ guideId: guide.guideId, origin: guide.allowedOrigins[0], name: guide.name });
        setMessage('Open the site in the browser rail and choose Reteach to record the replacement.');
      }}>Reteach this procedure</Button>}
      {history.length > 1 && <details><summary>Earlier revisions</summary>{history.filter(v => v !== guide.revision).map(revision =>
        <Button key={revision} disabled={busy} size="sm" onClick={() => void request('recover_taught', { revision })}>Restore revision {revision}</Button>)}</details>}
    </div>}
    {message && <p role="status">{message}</p>}
  </div>;
}
