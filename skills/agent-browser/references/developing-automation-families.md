# Develop an automation family

Load this guide when onboarding an application or developing a missing
capability. Start with the requested outcome and finish with one discoverable
candidate, a verification result and a family coverage report. Use [Family
discovery](family-discovery.md) for ordinary operation.

## Inventory and choose one capability

1. Follow the [inventory guide](family-inventory.md). Record stable owner
   references and revisions for existing profiles, SiteGuides, routines,
   playbooks, skills, ASBA integrations, APIs, MCP tools and historical
   procedures. Record gaps, overlaps, conflicting observations and access
   limits. Keep real identities, account and resource bindings, private
   evidence and annotations in local user or tenant storage.
2. Choose one useful outcome with observable evidence. Describe the goal and
   natural-language aliases, required inputs, result, eligible methods,
   prerequisites and effects, including reversibility, peer coordination and
   recovery. Establish the intended identity, workspace and resource before
   any effect. Record what is blocked, untested or outside this run's scope.
3. Gather the smallest evidence needed to adapt an existing procedure. Use an
   authorized exploration of the selected route, a synthetic fixture, prior
   procedures with their source revisions, or the operator's explanation. If
   an annotated demonstration is available, capture the starting state,
   what the person intended, the action and observed result, and any
   alternative or stopping conditions. Redact and retain it in the proper
   scope. Teach is optional. Apply the same success and stop checks to every
   input.

## Adapt a guide and stage a discovery candidate

1. List the supported states and how to verify them in a versioned SiteGuide.
   Reuse the [shared identity and navigation procedures](playbooks.md) where
   applicable. Consult [SiteGuide testing](siteguide-testing.md) to inspect
   existing guides and verify a correction via their normal interfaces.
2. Define each **routine** as one executable subtask with inputs, expected
   state, result and effects. Compose routines into a **playbook** with
   decision points, stop conditions and recovery. Verify the resulting
   resource and output independently of the action acknowledgment. When an
   effect is uncertain, reconcile the original operation before deciding
   whether it can be retried. Retain existing IDs, callable interfaces and
   recoverable guide revisions for current consumers.
3. Add a distinct capability to an extension using [the existing catalog
   format](family-discovery.md). Reference applicable identity, method and
   guide records by their existing IDs. Link the guide by its owner locator.
   Start with documented readiness for the applicable tuple if the procedure
   is documented. Test with the same natural-language discovery helper an
   operator would use. Resolve ambiguity before acting and check that the
   prior requests still discover their original routes. Keep candidate
   procedures out of the working guide catalog until qualified.
4. Preserve observed evidence with the [coverage report
   worksheet](../templates/family-coverage-report.md). A fixture can prove
   discovery and deterministic outcome checks for its own inputs. Establish
   installed readiness with a separate authorized run using the intended
   profile, workspace, method and actual resource. Seek independent fresh
   execution through ordinary installed discovery for meaningful new
   capabilities, with the relevant runtime and guide revisions retained.
5. Flag repeated manual steps for automation when frequency, failures,
   interventions or time justify the work. Name the reusable routine or
   composition, expected benefit, evidence needed and responsible owner.

## Compare installations

Use [family readiness](family-readiness.md) to compare evidence for the exact
revision, identity, workspace, method and profile. Preserve unresolved gaps
when dependencies change. Follow [portable families](portable-family.md)
to transfer reusable definitions. Bind local resources and verify outcomes
again at the destination. For a second application, see the
[Canva design lookup](canva-family.md) and its duplicate-title checks.

## Worked fixture without Teach

The [base catalog](../templates/automation-family.synthetic.json) already
routes “Find a design in Poster Studio” through the poster-search guide.
Inventory it as reusable search knowledge. Its browser method and Team
workspace are declared fixture routes. Reading status is a coverage gap.

Inspect the [synthetic observations](../templates/poster-studio-observations.synthetic.json).
The search view identifies results by title and reference. The details view
carries status. Adapt the search procedure by requiring an exact title and
a unique result within the intended workspace before handing the resource
reference to a details routine. The playbook verifies workspace, reference
and title again at readback. A missing or ambiguous search result stops it
before inspection. A details mismatch leaves the status unverified.

The [fixture extension](../templates/family-development.synthetic.json) adds
one discovery candidate using both poster-search and poster-status. The
second guide describes the details step above. These are synthetic guide
references. From the Agent Browser skill directory, run:

    node scripts/discover-family.mjs \
      --catalog templates/automation-family.synthetic.json \
      --extension templates/family-development.synthetic.json \
      -- 'Read design status in Poster Studio' \
      | node scripts/inspect-family-fixture.mjs 'Spring Poster'

The resulting coverage observation is **archived** for the team-spring
fixture design using the Team workspace and fixture browser method.
Substitute **Duplicate** or **Unknown** for the title to exercise a stop
before reading details. The runner accepts the bundled synthetic route
and uses bundled observations. Exit status 1 indicates an unverified outcome,
and 2 indicates an inapplicable or missing fixture route.

Compared with the base catalog, the candidate covers one additional
read-only goal. It reuses search and stops on duplicate titles before
reading details. The original find-design request keeps its route.
A follow-up could automate detail verification if status checks recur. The
fixture leaves installed workflow, peer concurrency, mutation and recovery
unverified. Its catalog readiness stays documented.

## Maintain a working procedure

Compare scoped observations with the previous report using
[family maintenance](family-maintenance.md). Keep private incident references
local. Group recurring failures before changing a procedure. Use the
[correction workflow](family-correction.md) for a narrow, independently
verified improvement. Preserve the prior revision. Reconcile an uncertain
outcome before considering any further attempt.
