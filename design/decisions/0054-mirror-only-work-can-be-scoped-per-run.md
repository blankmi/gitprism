---
type: Decision
title: Mirror-only source→dest work can be scoped per run with `--mirror <branch>` / `--no-mirror`
description: A mirror-only branch deleted on dest without being merged into a configured branch was recreated by every `sync` run, because every push to any source branch runs a full sync and decisions/0018 keeps no state that could tell "never synced" from "synced, then deleted". `gitprism sync --mirror <branch>` (repeatable) limits this run's source→dest work for mirror-only branches to the named ones; `--no-mirror` skips all mirror-only branches. Configured branches always run both directions. The mapping index (decisions/0046) is still reconstructed from every source branch and the full dest listing. The branch-push job passes the pushed branch; scheduled and manual backstop jobs pass `--no-mirror`. Unrelated pushes and backstop jobs then leave a deleted mirror-only branch absent; only a run whose scope includes it can recreate it: its own push pipeline (including a retry or delayed job), an explicit `--mirror <branch>`, or a bare `sync`.
tags: [architecture, branches, cli, scope]
status: stable
generated: { by: "human:michael.blank@evia.de", at: 2026-12-02T00:00:00Z }
---

# Context

[decisions/0017](0017-source-to-dest-mirrors-every-branch.md) mirrors every source
branch to dest. [decisions/0018](0018-branch-deletion-failure-modes.md) Case 2
withholds recreating a mirror-only branch with no dest ref only when its filtered
content is already in a configured branch's tip. Every other deleted mirror-only
branch is rebuilt and pushed by the next run: a PR closed without merge, a branch
merged into a branch that is not configured, a branch deleted by hand.

[playbooks/0001](../playbooks/0001-gitlab-pipeline-triggers.md) runs `sync` on every
push to any source branch, plus schedule and manual triggers. So a branch deleted on
dest comes back within minutes, although its source tip has not moved.

The operator's requirement: pushes to other branches and the scheduled/manual
backstop jobs must leave a branch deleted on dest absent. Accepted exception: a run
whose scope includes the branch (its own push pipeline, including a retry or delayed
job at the same source tip, an explicit `--mirror`, or a bare `sync`) can recreate it.

decisions/0018 keeps no persisted state. After dest deletes an unmerged branch, its
marker commits are unreachable from dest's heads, so the per-run mapping index
(decisions/0046) cannot tell "never synced" from "synced, then deleted". No
content check can.

Considered and rejected: a persisted record per mirrored branch
(`refs/gitprism/mirrored/<branch>` on source, holding the last mirrored source tip).
It covers retries and bare runs, but:

* A successful dest push followed by a failed record write, then a dest deletion,
  leaves the same ambiguity. `git push --atomic` and a lease protect updates within
  one receiving repository, not across dest and source
  ([git-push](https://git-scm.com/docs/git-push)).
* It needs answers for initial rollout, and for whether a moved tip that projects no
  change counts as an advance.
* It reverses decisions/0018's no-state principle and adds a write path to a
  non-branch ref namespace that hosts or protected-ref rules may refuse.

Prior art does not resolve this either: GitLab push mirroring re-pushes what the
source holds; Copybara keeps its state in dest commit labels, which are exactly what
dest deletion removes.

The trigger already knows which branch was pushed (GitLab: `CI_COMMIT_BRANCH`,
[predefined variables](https://docs.gitlab.com/ci/variables/predefined_variables/)).

# Decision

**1. Two new `sync` options.**

* `--mirror <BRANCH>` (repeatable): this run's source→dest work for mirror-only
  branches is limited to the named branches.
* `--no-mirror`: this run does no source→dest work for mirror-only branches;
  configured branches still sync both directions. Conflicts with `--mirror`.
* Both flags' help text says "mirror-only".
* Neither given: unchanged; every discovered branch is mirrored.

**2. Configured branches are never scoped out.** Every `config.branches` entry runs
dest→source and source→dest in every run, with or without these options. Naming a
configured branch in `--mirror` is accepted and changes nothing, so a push job can
pass whichever branch was pushed.

**3. Scope filters only the work list.** Source branches are still listed in full.
The mapping index (decisions/0046) is still reconstructed from every source branch
and the complete dest listing (decisions/0049). Out-of-scope mirror-only branches
are not counted in the progress total and get no completed line. Warnings for
source branches that cannot be listed (decisions/0024, 0047) are reported as before.

**4. Validation.** Each `--mirror` value must be a valid branch name
(`git::validate_branch_name`), checked before the operation lock, a fetch or a push.
A valid name with no local source branch is accepted and adds no mirror-only branch
to the work list: the pipeline may run after the branch was deleted on source. An
empty value is not a valid branch name and is rejected.

**5. No auto-expansion.** A scoped run does not add a parent or other related branch
to its scope. Catch-up for missed mirror-only work is an explicit run that names the
branch, or a bare `sync`. Explicit scope does not by itself clear a per-branch halt
(e.g. decisions/0052's reuse refusal); that halt's own remedy applies.

**6. Deployment (playbooks/0001).** The branch-push job, restricted to branch push
pipelines (`$CI_PIPELINE_SOURCE == "push" && $CI_COMMIT_BRANCH`), runs
`gitprism sync --mirror "$CI_COMMIT_BRANCH"`. The scheduled and manual backstop jobs
run `gitprism sync --no-mirror`. Manual recovery for a mirror-only branch is a
separate, explicit `gitprism sync --mirror <branch>`. Tag, merge-request and other
pipelines do not run the push job, so they never pass an empty branch name.

# Why

* Stateless. The tool stays trigger-agnostic: it gains a scope parameter, not
  knowledge of triggers. Which branch changed is information the trigger already
  has; persisting it again inside gitprism would duplicate it with weaker
  consistency (see Context).
* Follows the project rule to prefer operator intervention over novel automation:
  the residual cases are recovered by naming the branch.
* Configured branches stay outside the scope because their catch-up (schedule,
  manual) and recovery (`--recreate-dest`, decisions/0053) depend on running
  regardless of trigger.

# Consequences

* A deleted mirror-only branch is recreated only by a run whose scope includes it:
  its own push pipeline, a retry or delayed job of that pipeline (even at the same
  source tip), an explicit `--mirror`, or a bare `sync`. Bare `sync` keeps today's
  behavior.
* A failed push pipeline for a mirror-only branch is not caught up by the schedule.
  The operator retries it or runs `sync --mirror <branch>`.
* Ordering across branches is no longer within one run. A child branch can publish
  before its parent's run:
  * Parent with no dest ref yet: the child replays the shared prefix from the older
    anchor; the parent's later run resolves the shared commit through the child's
    dest history (decisions/0046 excludes only parent-only provenance).
  * Parent with an existing dest ref and unmapped changes: the parent's later run
    may try to reuse the child's projection (decisions/0052) and halt if the
    parent's dest line has content the child did not inherit.
  * A stacked PR on dest can show the parent's changes until the parent's job runs.
  Both orders are pinned by tests (Tests 7). Once a child projection is published,
  any later run, scoped or bare, sees it.
* decisions/0018 Case 2 still applies inside the scope.
* Amends playbooks/0001's job commands. decisions/0017's "mirror every branch" now
  holds for a bare run; a scoped run mirrors a subset.

# Tests

1. CLI: `--mirror a --mirror b` parses; `--mirror x --no-mirror` is rejected;
   an invalid `--mirror` value is rejected before any lock, fetch or push.
2. `--mirror a` with mirror-only `a` and `b`, where `b` has an existing dest ref and
   a pending source commit: only `a` is pushed; `b`'s dest ref is unchanged.
3. The operator scenario: a mirror-only branch is synced, then deleted on dest; a
   `--mirror <other>` run and a `--no-mirror` run do not recreate it; a
   `--mirror <it>` run does.
4. Configured branches sync both directions under `--no-mirror` and under
   `--mirror <unrelated>`, including a dest→source import.
5. `--mirror` naming a configured branch or a valid nonexistent branch succeeds and
   adds no mirror-only work; configured phases still run.
6. Anchor: a scoped run of a mirror-only branch whose nearest mapping belongs to an
   out-of-scope branch anchors on that mapping (index built from all branches).
7. Ordering, each with one fixed expected result:
   a. Two new mirror-only branches, parent and child: `--mirror child` creates only
      the child; the parent stays absent; a later `--mirror parent` creates the
      parent reusing the child's shared projection (asserted by ancestry/OID).
   b. Existing mirror-only parent (not a configured branch) with unmapped changes,
      child run first, then the parent's run. The expected result is derived from
      decisions/0052 before the test is written and pinned exactly: on success the
      dest refs' OIDs/ancestry, on refusal the specific diagnostic and the parent's
      unchanged dest ref.
8. Progress total excludes out-of-scope branches.
