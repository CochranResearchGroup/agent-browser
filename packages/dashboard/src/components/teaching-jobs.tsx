'use client';

import { useEffect, useState } from 'react';
import { TaughtGuideEditor } from './taught-guide-editor';
import { Button } from '@/components/ui/button';
import type { SiteGuidesTransport } from '@/lib/workspace-siteguides';

type Status = 'processing' | 'needs_answer' | 'ready' | 'failed';
interface TeachingJob {
  draftId: string;
  guideId?: string;
  status: Status;
  name?: string;
  site?: string;
  question?: string;
  failure?: string;
  conflict?: boolean;
}
const labels: Record<Status, string> = {
  processing: 'Processing', needs_answer: 'Needs your answer',
  ready: 'Ready for agents', failed: 'Failed',
};

/** Poll only while this library is open and has unfinished interpretation. */
export function TeachingJobs({ transport }: { transport: SiteGuidesTransport }) {
  const [before, setBefore] = useState<number>();
  const [nextCursor, setNextCursor] = useState<number>();
  const [loaded, setLoaded] = useState(false);
  const [jobs, setJobs] = useState<TeachingJob[]>([]);
  const [version, refresh] = useState(0);
  const [error, setError] = useState('');
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState('');
  useEffect(() => {
    let current = true;
    let timer: ReturnType<typeof setTimeout>;
    const load = async (draftIds?: string[]) => {
      try {
        const response = await transport({ operation: 'list_capture_jobs', ...(draftIds ? { draftIds } : { before }) });
        if (!current) return;
        const updates: TeachingJob[] = response.jobs;
        const changed = new Map(updates.map(job => [job.draftId, job]));
        const published = new Map(updates.filter(job => job.status === 'ready' && job.guideId)
          .map(job => [job.guideId, job.draftId]));
        setJobs(previous => draftIds ? previous.flatMap(job => {
          if (!draftIds.includes(job.draftId)) {
            const successor = job.guideId && published.get(job.guideId);
            return job.status === 'ready' && successor && successor !== job.draftId ? [] : [job];
          }
          const replacement = changed.get(job.draftId);
          return replacement ? [replacement] : [];
        }) : updates);
        if (!draftIds) setNextCursor(response.nextCursor ?? undefined);
        setLoaded(true);
        setError('');
        const pending = updates.filter(job => job.status === 'processing').map(job => job.draftId);
        if (pending.length) {
          timer = setTimeout(() => void load(pending), 5000);
        }
      } catch {
        if (current) setError('Could not load teaching progress.');
      }
    };
    void load();
    return () => { current = false; clearTimeout(timer); };
  }, [transport, version, before]);

  async function resume(job: TeachingJob, choice?: 'working' | 'recorded') {
    setBusy(job.draftId);
    try {
      await transport(choice ? { operation: 'resolve_taught', draftId: job.draftId, expectedRevision: (await transport({operation:'inspect_taught',draftId:job.draftId})).guide.revision, question:job.question, choice } : job.status === 'failed'
        ? { operation: 'retry_capture', draftId: job.draftId }
        : { operation: 'answer_capture', draftId: job.draftId, question: job.question, answer: answers[job.draftId] });
      setAnswers(previous => ({ ...previous, [job.draftId]: '' }));
      refresh(v => v + 1);
    } catch {
      setError('Could not resume this teaching job. Reload its status and try again.');
    } finally {
      setBusy('');
    }
  }

  if (!jobs.length && !error && before === undefined) {
    return loaded ? <p>Stop a teaching recording in the browser rail to add a guide.</p> : null;
  }
  return <section aria-label="Teaching progress" className="space-y-2">
    {error && <p role="status">{error} <Button onClick={() => refresh(v => v + 1)}>Reload</Button></p>}
    {jobs.map(job => <article key={job.draftId} className="rounded border px-3 py-2">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <strong>{job.name || job.site || 'Recorded demonstration'}</strong>
        <span role="status" className="text-xs">{labels[job.status]}</span>
      </div>
      {job.status === 'ready' && <TaughtGuideEditor draftId={job.draftId} transport={transport} onChange={() => refresh(v => v + 1)} />}
      {job.conflict && <div><p>{job.question}</p><Button disabled={!!busy} onClick={() => void resume(job, 'working')}>Keep working instructions</Button><Button disabled={!!busy} onClick={() => void resume(job, 'recorded')}>Use recorded instructions</Button></div>}
      {job.status === 'needs_answer' && !job.conflict && <form className="mt-2 space-y-1" onSubmit={e => { e.preventDefault(); void resume(job); }}>
        <label className="block">{job.question}
          <input className="block w-full rounded border p-1" value={answers[job.draftId] || ''} maxLength={4000}
            onChange={e => setAnswers(previous => ({ ...previous, [job.draftId]: e.target.value }))} />
        </label>
        <Button size="sm" type="submit" disabled={!!busy || !answers[job.draftId]?.trim()}>Send answer</Button>
      </form>}
      {job.status === 'failed' && <div className="mt-2">
        <p>{job.failure}</p><Button size="sm" disabled={!!busy} onClick={() => void resume(job)}>Retry</Button>
      </div>}
    </article>)}
    {nextCursor !== undefined && <Button onClick={() => setBefore(nextCursor)}>Older teaching jobs</Button>}
    {before !== undefined && <Button onClick={() => setBefore(undefined)}>Newest teaching jobs</Button>}
  </section>;
}
