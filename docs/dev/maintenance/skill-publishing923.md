# Publish one browser skill

Product lane: PL-PLATFORM
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/923
Branch: platform/skill-consolidation-923

PR 924 staged six skills. The operator subsequently chose one self-contained
agent-browser skill. A tester can go from a failed SiteGuide step to a defect
report or a guide correction without switching skills. Keep service diagnostics
and Electron attachment in the same package. Leave standalone guides in Git.

Check the declaration, local references and staged contents against pushed
main. Hold promotion for operator review. The agent-skills maintainer handles
client profiles and archives. Keep the Slack Receipts router.
