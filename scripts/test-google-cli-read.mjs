import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const verifier = fileURLToPath(
  new URL(
    "../skills/agent-browser-auth-google/scripts/verify-google-cli-read.mjs",
    import.meta.url,
  ),
);
const account = "agent@example.com";
const project = "example-project";
const originalId = "a".repeat(32);
const resumedId = "b".repeat(32);
const request = {
  cli: "gcloud",
  operation: null,
  args: ["projects", "describe", project],
  account,
  project,
  timeout_seconds: 30,
};
const job = {
  id: originalId,
  status: "completed",
  cli: "gcloud",
  account,
  project,
  request,
  command: [
    "/fixture/bin/gcloud",
    ...request.args,
    "--account", account,
    "--format=json", "--quiet",
    "--project", project,
  ],
  exit_code: 0,
  stdout: JSON.stringify({ projectId: project, name: "private fixture label" }),
  output_truncated: false,
};

function check(original, resumed) {
  const result = spawnSync(process.execPath, [verifier], {
    input: JSON.stringify({
      expected: { jobId: originalId, account, project },
      original,
      resumed,
    }),
    encoding: "utf8",
  });
  assert.ifError(result.error);
  assert.equal(result.stderr, "");
  assert.doesNotMatch(result.stdout, /private fixture|example\.com|example-project/);
  return { exit: result.status, ...JSON.parse(result.stdout) };
}

test("browser authentication completion by itself and a failed resumed read remain incomplete", () => {
  const original = { ...job, status: "authenticated", resumed_job: resumedId };
  const resumed = {
    ...job,
    id: resumedId,
    exit_code: 1,
    stderr: "ERROR: PERMISSION_DENIED private fixture detail",
    stdout: "",
  };
  assert.deepEqual(check({ ...original, status: "authentication_complete", resumed_job: undefined }), {
    exit: 1,
    status: "incomplete",
    reason: "read_unsettled",
  });
  assert.deepEqual(check(original, resumed), {
    exit: 1,
    status: "incomplete",
    reason: "access_denied",
  });
});

test("the CLI command must select the same principal as the router request", () => {
  const command = job.command.map((arg) => arg === account ? "other@example.com" : arg);
  assert.deepEqual(check({ ...job, command }), {
    exit: 1,
    status: "incomplete",
    reason: "read_context_mismatch",
  });
});

test("the original read and its owner-linked continuation prove the exact project", () => {
  const original = { ...job, status: "authenticated", resumed_job: resumedId };
  const resumed = { ...job, id: resumedId };
  assert.deepEqual(check(job), { exit: 0, status: "verified" });
  assert.deepEqual(check(original, resumed), { exit: 0, status: "verified" });
  for (const candidate of [undefined, job, { ...resumed, resumed_job: originalId }]) {
    assert.deepEqual(check(original, candidate), {
      exit: 1,
      status: "incomplete",
      reason: "resumed_job_unverified",
    });
  }
  for (const candidate of [
    { ...resumed, stdout: JSON.stringify({ projectId: "other-project" }) },
    { ...resumed, output_truncated: true },
  ]) {
    assert.deepEqual(check(original, candidate), {
      exit: 1,
      status: "incomplete",
      reason: "read_result_unverified",
    });
  }
});

test("a gcloud read that reports denied access or a missing project remains ambiguous", () => {
  const original = { ...job, status: "authenticated", resumed_job: resumedId };
  const resumed = {
    ...job,
    id: resumedId,
    exit_code: 1,
    stderr: "ERROR: (gcloud.projects.describe) [agent@example.com] does not have permission to access projects instance [example-project] (or it may not exist): The caller does not have permission. This command is authenticated as agent@example.com which is the active account specified by the [core/account] property",
    stdout: "",
  };
  assert.deepEqual(check(original, resumed), {
    exit: 1,
    status: "incomplete",
    reason: "access_denied_or_project_missing",
  });
});
