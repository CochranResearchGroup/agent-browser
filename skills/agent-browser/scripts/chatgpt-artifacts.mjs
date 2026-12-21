import { readFileSync } from 'node:fs';

const contextFields = ['identityId', 'profileRef', 'workspaceRef', 'taskRef', 'tabRef'];

function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function matchesContext(value, original) {
  return contextFields.every((field) => value?.[field] === original[field]);
}

function observes(value, source, ...earlier) {
  return value?.source === source && nonempty(value.evidenceRef) &&
    earlier.every((observation) => observation.evidenceRef !== value.evidenceRef);
}

function matchesRequest(request, original, ...earlier) {
  return matchesContext(request, original) && nonempty(request.requestRef) &&
    earlier.every((prior) => prior.requestRef !== request.requestRef);
}

function validOriginal(discovery, original) {
  const fields = [...contextFields, 'inputName', 'inputDigest', 'promptRef', 'outputName', 'destinationRef'];
  return discovery?.evidenceScope === 'synthetic' && discovery.status === 'matched' &&
    discovery.application?.id === 'chatgpt' && discovery.capability?.id === 'chatgpt.document-critique' &&
    fields.every((field) => nonempty(original?.[field])) &&
    Array.isArray(original.requiredPhrases) && original.requiredPhrases.length > 0 &&
    original.requiredPhrases.every(nonempty) &&
    Array.isArray(discovery.identities) && discovery.identities.some((identity) =>
      identity?.id === original.identityId && identity.profileRef === original.profileRef &&
      identity.ref === original.workspaceRef);
}

function verdict(status, nextAction) {
  return { evidenceScope: 'synthetic', status, nextAction, retryAllowed: false };
}

/** Assess synthetic observations without opening a browser, reading a private file, or echoing evidence. */
function assess(input) {
  const { discovery, original, workspace, upload, attachment, send, reply, download, downloads, file } = input ?? {};
  if (!validOriginal(discovery, original)) {
    return verdict('invalid_fixture', 'review_fixture');
  }
  if (!matchesContext(workspace, original) || !observes(workspace, 'workspace_switcher')) {
    return verdict('workspace_unverified', 'inspect_original_workspace');
  }
  if (!matchesRequest(upload, original) || !matchesContext(attachment, original) ||
      !observes(attachment, 'composer', workspace) || attachment.requestRef !== upload.requestRef ||
      attachment.count !== 1 || attachment.state !== 'ready' || !nonempty(attachment.attachmentRef) ||
      attachment.inputName !== original.inputName || attachment.inputDigest !== original.inputDigest) {
    return verdict('upload_unresolved', 'inspect_original_attachment');
  }
  if (!matchesRequest(send, original, upload) || !matchesContext(reply, original) ||
      !observes(reply, 'conversation', workspace, attachment) || reply.requestRef !== send.requestRef ||
      reply.promptRef !== original.promptRef || reply.attachmentRef !== attachment.attachmentRef ||
      !nonempty(reply.conversationRef) || !nonempty(reply.userTurnRef) || reply.replyTo !== reply.userTurnRef ||
      reply.matchingUserTurns !== 1 || reply.state !== 'complete' ||
      reply.outputName !== original.outputName || !nonempty(reply.artifactRef)) {
    return verdict('critique_unresolved', 'inspect_original_turn');
  }

  const candidates = Array.isArray(downloads) ? downloads.filter((record) =>
    record?.requestRef === download?.requestRef || record?.destinationRef === original.destinationRef) : [];
  const [completed] = candidates;
  if (!matchesRequest(download, original, upload, send) ||
      download.destinationRef !== original.destinationRef || download.conversationRef !== reply.conversationRef ||
      download.artifactRef !== reply.artifactRef || candidates.length !== 1 ||
      !matchesContext(completed, original) || !observes(completed, 'download_history', workspace, attachment, reply) ||
      completed.requestRef !== download.requestRef || completed.artifactRef !== download.artifactRef ||
      completed.conversationRef !== download.conversationRef || completed.outputName !== original.outputName ||
      completed.destinationRef !== download.destinationRef || completed.state !== 'complete' ||
      !Number.isSafeInteger(completed.byteLength) || completed.byteLength <= 0) {
    return verdict('download_unresolved', 'inspect_original_transfer');
  }
  if (!observes(file, 'local_read', workspace, attachment, reply, completed) ||
      file.destinationRef !== download.destinationRef || !nonempty(file.text) ||
      Buffer.byteLength(file.text) !== completed.byteLength ||
      !original.requiredPhrases.every((phrase) => file.text.includes(phrase))) {
    return verdict('artifact_unverified', 'inspect_delivered_file');
  }
  return verdict('complete', 'collect_verified_local_artifact');
}

let input;
try {
  input = JSON.parse(readFileSync(0, 'utf8'));
} catch {
  // The verdict excludes input and parser diagnostics.
}
const result = assess(input);
console.log(JSON.stringify(result));
if (result.status === 'invalid_fixture') process.exitCode = 2;
