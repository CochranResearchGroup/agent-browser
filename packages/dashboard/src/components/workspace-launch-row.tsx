"use client";

import { CircleAlert, LoaderCircle, Monitor, RotateCw, Settings2 } from "lucide-react";
import type { WorkspaceLaunch } from "@/hooks/use-workspace-launch";

export function WorkspaceLaunchRow({ row, retry, select, choose }: {
  row: WorkspaceLaunch; retry: () => void; select: () => void; choose: () => void;
}) {
  if (row.phase === "ready") return <button className="native-workspace-browser" type="button" onClick={select}>
    <Monitor size={14} aria-hidden="true" /><span>{row.browser}<small>{row.result?.sessionName}</small></span>
  </button>;
  const waiting = row.phase === "opening";
  return <div className="workspace-launch-operation">
    <div role="status">{waiting ? <LoaderCircle size={14} aria-hidden="true" /> : <CircleAlert size={14} aria-hidden="true" />}
      {waiting ? <button type="button" onClick={select}>Opening {row.browser}…</button> : <span>{row.browser}</span>}
    </div>
    {!waiting && <><p role="alert">{row.message}</p>
      {row.intent || row.phase === "uncertain" ? <button type="button" onClick={retry}><RotateCw size={13}/>Retry</button> : null}
      {row.phase === "failed" && <button type="button" onClick={choose}><Settings2 size={13}/>Change choices</button>}
    </>}
  </div>;
}
