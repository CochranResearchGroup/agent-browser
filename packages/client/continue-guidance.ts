const processLoss = 'original_process_unverified_or_lost';
const resumeCondition = 'Check browser_reconnect using operation status and the task ID in recovery.arguments. '
  + 'Status reads retained task metadata. Resume browser work only after fresh evidence verifies the original browser process and target. '
  + 'Reconnect status cannot establish whether an earlier action completed. Before deciding what to do about that action, '
  + 'call browser_command with action task_operation, the original taskId and its requestId in params. '
  + 'Browser-wide pending counts cannot establish the outcome. Do not replay uncertain operations.';

// Use the pinned runtime's JSON layout to make a surgical edit. Serializing
// either envelope again could round native operation references or JSON-RPC IDs.
export function formatContinueReply(line: string): string {
  if (!line.includes(processLoss)) return line;
  let content;
  let data;
  try {
    const reply = JSON.parse(line);
    if (reply?.jsonrpc !== '2.0' || reply.error || reply.result?.isError !== false
        || 'structuredContent' in reply.result) return line;
    content = reply.result.content?.[0];
    if (content?.type !== 'text' || typeof content.text !== 'string') return line;
    const payload = JSON.parse(content.text);
    if (payload?.tool !== 'browser_continue' || payload.success !== true) return line;
    data = payload.data;
  } catch {
    return line;
  }
  if (data?.status !== 'intervention_required' || data.reason !== processLoss
      || typeof data.taskId !== 'string' || data.recovery?.tool !== 'browser_reconnect'
      || data.recovery.arguments?.operation !== 'status' || data.recovery.arguments.taskId !== data.taskId
      || typeof data.recovery.resumeCondition !== 'string') return line;

  const field = '\n      "resumeCondition": ';
  const original = field + JSON.stringify(data.recovery.resumeCondition);
  const text: string = content.text;
  const start = text.indexOf(original);
  if (start < 0 || start !== text.lastIndexOf(original)) return line;
  const updated = text.slice(0, start) + field + JSON.stringify(resumeCondition)
    + text.slice(start + original.length);

  const textField = '"text":';
  const encoded = textField + JSON.stringify(text);
  const offset = line.indexOf(encoded);
  if (offset < 0 || offset !== line.lastIndexOf(encoded)) return line;
  return line.slice(0, offset) + textField + JSON.stringify(updated) + line.slice(offset + encoded.length);
}
