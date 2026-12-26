/** Retained evidence is not current browser/page or task-completion proof. */
export interface TaskBriefing {
  schemaVersion: 'agent-browser.task-briefing.v1';
  taskId: string;
  profileId: string;
  browserId: string;
  /** Retained process ID only; consumers must verify current physical ownership. */
  processPid?: number | null;
  tabId: string | null;
  targetId: string | null;
  contextEvidence: 'retained_not_live';
  currentTargetState: 'retained_not_live' | 'missing_or_conflicting';
  lastActivityAtMs: number;
  goal: { status: 'missing' | 'caller_supplied'; taskName?: string | null; purpose?: string | null; requestId?: string | null; jobId?: string | null; [key: string]: unknown };
  lastVerifiedOutcome: { status: 'missing' | 'historical_verified_navigation'; observedAtMs?: number; taskCompletion?: 'unverified'; [key: string]: unknown };
  artifacts: { status: 'not_recorded' | 'recorded_references_not_revalidated'; references: Array<{artifactId: string; kind: string; handle: string; observedAtMs: number} | {source: 'task_operation'; operationId: string; artifactId: string; kind: 'screenshot'; availability: 'not_revalidated'}> | null };
  tabLifetime?: {
    inactivityMs: number | null;
    pressureInactivityMs: number | null;
    policySource: string | null;
    activityObservedAtMs: number | null;
    deadlineAtMs: number | null;
  } | null;
  retentionHolds?: Array<RetentionReason & {
    targetId: string;
    browserId: string;
    evidenceId: string | null;
  }>;
  /** Historical receipt, separate from current retention evidence. */
  lastRetentionObservation?: {
    receiptCompletedAtMs: number;
    holds: Array<RetentionReason & {
      targetIdSha256: string;
      evidenceIdSha256: string | null;
    }>;
  } | null;
  assistance: { status: string; [key: string]: unknown };
  control: {
    epoch: number;
    owner: string;
    pauseReads: boolean;
    cooperativeOnly: true;
    /** Browser-wide outstanding count, including flights on peer tasks. */
    pendingOutcomeCount?: number;
    pendingOutcomes?: Array<{
      requestId: string;
      state: string;
      dispatchScope:
        | { kind: 'browser' }
        | {
          /** Dispatch evidence for this task's exact target only. */
          kind: 'other_target';
          proof: 'terminal_checkbox_dispatch';
          tabId: string;
          targetId: string;
          processPid: number;
        };
    }>;
    outcomesTruncated?: boolean;
  };
  uncertainOperations: Array<{source: string; operationId: string; action?: string; retryAllowed: boolean; scope?: string; state?: string}>;
  uncertaintyTruncated: boolean;
  legacyRequestAttribution: 'exact_retained_lane' | 'ambiguous_excluded';
  browserEffects: 'none';
  liveObservation: 'not_performed';
}
interface RetentionReason {
  scope: string;
  reasonCode: string;
  expiresAtMs: number | null;
  recovery: string;
}
export function getTaskBriefing(options: { baseUrl: string; taskId: string; headers?: Record<string,string>; signal?: AbortSignal; fetch?: typeof globalThis.fetch }): Promise<TaskBriefing>;

export interface TaskOperation {
  requestId: string;
  taskId: string;
  profileId: string;
  browserId: string;
  tabId: string;
  targetId: string;
  processPid: number;
  controlEpoch: number;
  action: string;
  state: 'pending' | 'owner_acknowledged' | 'uncertain' | 'owner_refused_no_effect';
  createdAtMs: number;
  completedAtMs: number | null;
  evidenceReferences: Record<string, string>;
  /** Only an explicit new download can be retried. The original ID always reads history. */
  retryAllowed: boolean;
  retryWithNewRequestId?: true;
  warning?: string;
  siteOutcome: 'unverified';
}
export interface TaskOperationResponse {
  schemaVersion: 'agent-browser.task-operation.v1';
  operation: TaskOperation;
  currentContext: 'retained_matches' | 'changed_or_missing';
  liveObservation: 'not_performed';
  nextAction: 'inspect_current_task_do_not_replay_original' | 'reconcile_original_outcome' | 'recover_or_retry_download';
}
export function getTaskOperation(options: {baseUrl: string; taskId: string; requestId: string; headers?: Record<string,string>; signal?: AbortSignal; fetch?: typeof globalThis.fetch}): Promise<TaskOperationResponse>;
