import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

const jobIdPattern = /^[a-f0-9]{32}$/;
const accountPattern = /^[a-z0-9._+%-]+@[a-z0-9.-]+$/i;
const projectPattern = /^[a-z][a-z0-9-]{4,61}[a-z0-9]$/;

function incomplete(reason) {
  return { status: "incomplete", reason };
}

function matchesContext(job, expected) {
  const args = ["projects", "describe", expected.project];
  const selectors = [
    "--account", expected.account,
    "--format=json", "--quiet",
    "--project", expected.project,
  ];
  return (
    job?.cli === "gcloud" &&
    job.account === expected.account &&
    job.project === expected.project &&
    job.request?.cli === "gcloud" &&
    job.request.account === expected.account &&
    job.request.project === expected.project &&
    job.request.operation === null &&
    isDeepStrictEqual(job.request.args, args) &&
    Array.isArray(job.command) &&
    typeof job.command[0] === "string" &&
    job.command[0].length > 0 &&
    isDeepStrictEqual(job.command.slice(1), [...args, ...selectors])
  );
}

// Input is a private envelope of direct gcloud-mcp inspect_job responses.
function verify({ expected, original, resumed }) {
  if (
    typeof expected?.jobId !== "string" ||
    !jobIdPattern.test(expected.jobId) ||
    typeof expected.account !== "string" ||
    !accountPattern.test(expected.account) ||
    typeof expected.project !== "string" ||
    !projectPattern.test(expected.project)
  ) {
    return incomplete("invalid_evidence");
  }
  if (original?.id !== expected.jobId) return incomplete("original_job_mismatch");
  if (!matchesContext(original, expected)) return incomplete("read_context_mismatch");

  let read = original;
  if (original.resumed_job !== undefined) {
    if (
      original.status !== "authenticated" ||
      typeof original.resumed_job !== "string" ||
      !jobIdPattern.test(original.resumed_job) ||
      original.resumed_job === original.id ||
      resumed?.id !== original.resumed_job ||
      resumed.resumed_job !== undefined
    ) {
      return incomplete("resumed_job_unverified");
    }
    if (!matchesContext(resumed, expected)) return incomplete("read_context_mismatch");
    read = resumed;
  } else if (resumed !== undefined) {
    return incomplete("resumed_job_unverified");
  }

  if (read.status !== "completed") return incomplete("read_unsettled");
  if (read.exit_code !== 0) {
    const error = typeof read.stderr === "string" ? read.stderr : "";
    if (/\bPERMISSION_DENIED\b/.test(error)) return incomplete("access_denied");
    if (
      error.startsWith("ERROR: (gcloud.projects.describe)") &&
      error.includes("(or it may not exist): The caller does not have permission.")
    ) {
      return incomplete("access_denied_or_project_missing");
    }
    return incomplete("read_failed");
  }
  if (read.output_truncated !== false || typeof read.stdout !== "string") {
    return incomplete("read_result_unverified");
  }
  const resource = JSON.parse(read.stdout);
  if (resource?.projectId !== expected.project) return incomplete("read_result_unverified");
  return { status: "verified" };
}

let result;
try {
  result = verify(JSON.parse(readFileSync(0, "utf8")));
} catch {
  result = incomplete("invalid_evidence");
}
console.log(JSON.stringify(result));
process.exitCode = result.status === "verified" ? 0 : 1;
