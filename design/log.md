## 2026-08-13

**Creation**: Bootstrapped the `design/` OKF bundle. Captured the initial workflow as `requirements/0001-workflow-and-scope.md` and recorded prior-art research on josh, git-subtree, and git-filter-repo under `references/`.

**Update**: Decided [decisions/0001](decisions/0001-build-bespoke-rust-tool.md) — bespoke Rust engine, josh as design reference only, not a dependency.

**Update**: Added [references/copybara](references/copybara.md) — Google's origin/destination migration tool; contributes a workflow-mode vocabulary (SQUASH/ITERATIVE/CHANGE_REQUEST) and a stateless, commit-trailer-based alternative to josh's git-notes+cache for where sync bookkeeping lives.

**Update**: Added [references/jujutsu](references/jujutsu.md) and decided [decisions/0002](decisions/0002-hybrid-git-backend.md) — git2-rs for local object/merge work, real `git` subprocess for push/fetch, following jj's precedent.

**Update**: Decided [decisions/0003](decisions/0003-mapping-state-in-commit-trailers.md) — commit-message trailers (`Gitprism-Source-Commit` / `Gitprism-Dest-Commit`) hold the sync state; same mechanism gives resume-point and loop-prevention for free. Precedented by Copybara's `GitOrigin-RevId` and git-subtree's `git-subtree-split` trailers.

**Update**: Decided [decisions/0004](decisions/0004-exclude-list-versioned-in-source.md) — exclude-list is a committed, gitignore-style file inside source, following josh's workspace-file precedent.

**Update**: Decided [decisions/0005](decisions/0005-branch-pairs-are-a-configured-list.md) — branch pairs are a configured list from day one; an initial "single pair, generalize later" framing was argued down on the grounds that N pairs cost the same as 1 once trailer scans are recognized as already ref-scoped.

**Update**: Decided [decisions/0006](decisions/0006-setup-uses-real-shared-history.md) — source's initial commit is a real child of dest's tip commit (git-subtree `add`-style), so every future source<->dest merge has a native git merge-base instead of a hand-rolled substitute.

**Update**: Decided [decisions/0007](decisions/0007-conflict-policy-hard-stop.md) (hard-stop on real conflicts) and [decisions/0008](decisions/0008-ship-resolve-helper.md) (ship a `gitprism resolve` helper so a human can act on that from outside the pipeline run that hit it).

**Update**: Decided [decisions/0009](decisions/0009-push-race-refetch-and-recompute.md) — a lost ff-only push race on the source→dest side is handled by refetch-and-recompute, not rebase.

**Update**: Added the `playbooks/` bundle and [playbooks/0001](playbooks/0001-gitlab-pipeline-triggers.md) — GitLab CI trigger setup (push for source→dest, push-piggyback + manual + schedule for dest→source) is deployment guidance, not a gitprism architecture decision, since the tool is trigger-agnostic by construction.

**Update**: Decided [decisions/0010](decisions/0010-preserve-author-stamp-committer.md) (preserve author, gitprism stamps committer — matching git's own cherry-pick/rebase convention) and [decisions/0011](decisions/0011-exclude-list-is-gitignore-syntax.md) (exclude-list is `.gitprismignore`, exact `.gitignore` syntax, self-excluding by default). These close out the remaining open questions from `requirements/0001`.

## 2026-08-14

**Update**: First code lands. All architecture decisions were stable and no
requirements were open, so this was a scaffolding choice, not a design decision:
`cargo init`, `clap` (derive) for the CLI, `anyhow` for error handling. Three
subcommands stubbed out matching the design directly — `setup` (decisions/0006),
`sync` (playbooks/0001 — one command, both directions, per configured pair),
`resolve <pair>` (decisions/0008) — each currently just fails loudly with "not yet
implemented" rather than pretending to work. No git logic yet; no config format
decided yet (`--config` flag exists but nothing parses it).

**Update**: Decided [decisions/0012](decisions/0012-config-versioned-in-source.md) —
config is `.gitprism.toml`, versioned in source (same as the CI pipeline file the
user already adds themselves), self-excluding like `.gitprismignore`
([decisions/0011](decisions/0011-exclude-list-is-gitignore-syntax.md)). `setup`
reads it from disk before source's first commit exists, since source has no history
yet at that point; every later command reads it from the committed tree.

**Update**: First `setup` implementation lands, plus a clarification to
[decisions/0012](decisions/0012-config-versioned-in-source.md): "no repo yet" at
`setup` time means no *commit history* yet, not no git repository — `setup` requires
an already-`git init`'d, completely empty repo (discovered by walking upward from cwd,
same as `git` itself), erroring like any other git command outside a repo rather than
auto-`init`-ing one. Also settled through code review: `setup` grafts every configured
pair (not just one primary branch), rolls back this run's branches if a later pair
fails partway through (including a checkout conflict), and checks out the first
pair's branch with a safe (non-forced) checkout so a stray local file that collides
with dest's content is reported as a conflict rather than silently overwritten.

**Update**: `sync`'s source→dest direction lands (dest→source, which can hit
[decisions/0007](decisions/0007-conflict-policy-hard-stop.md)'s conflict hard-stop, is
still unimplemented). Same discovery convention as `setup`
([decisions/0012](decisions/0012-config-versioned-in-source.md)): no source-location
config, cwd is a git-style discovery start point. Per configured pair: fetch dest's
tip, find the resume point by scanning dest's history for the most recent
`Gitprism-Source-Commit` trailer ([decisions/0003](decisions/0003-mapping-state-in-commit-trailers.md)),
falling back to `merge_base(source, dest)` — always `setup`'s original graft
parent — the first time a pair is ever synced. Every pending source commit is
filtered using *that commit's own* `.gitprismignore`, not the current tip's, so a
change to the exclude-list takes effect from the commit that made it, not
retroactively ([decisions/0004](decisions/0004-exclude-list-versioned-in-source.md),
[decisions/0011](decisions/0011-exclude-list-is-gitignore-syntax.md)); a commit that
filters to no change from its parent is skipped entirely rather than pushed empty
(requirements/0001); a commit already carrying `Gitprism-Dest-Commit` (dest→source's
own prior output) is skipped as loop prevention. The whole pending chain is built as
loose commit objects and pushed by raw oid in one `git push <oid>:<dest_branch>` —
real `git`'s own non-force default is what actually enforces fast-forward-only here,
not custom logic. A rejected (non-fast-forward) push is handled by refetching dest and
recomputing the chain from scratch against its new tip, bounded to 3 retries
([decisions/0009](decisions/0009-push-race-refetch-and-recompute.md)) — no new
decision needed for any of this, it's what 0003/0004/0009/0011 already specify.

**Update**: Code review caught three real bugs in that first `sync` pass, all fixed:
(1) the exclude-list was read per-*commit* from that commit's own historical tree,
contradicting [decisions/0004](decisions/0004-exclude-list-versioned-in-source.md)'s
explicit "apply the current list at processing time, not a historical
reconstruction" — fixed by loading it once per pair, from source's current tip, before
filtering anything. (2) source→dest was replacing dest's entire tree with source's
filtered snapshot on every push; since dest→source isn't implemented yet, dest can
carry independent content (e.g. a PR merged straight to dest) that snapshot silently
drops even though the ref update is a legitimate fast-forward — fixed by refusing to
sync a pair at all unless dest's tip is a point gitprism itself already accounts for
(its own last push, or unmoved since `setup`'s graft), rather than picking a
merge/patch policy that's properly dest→source's job. (3) every push failure was
retried as if it were the fast-forward race
[decisions/0009](decisions/0009-push-race-refetch-and-recompute.md) describes,
including auth/hook/network failures that must fail immediately — fixed by
classifying `git push`'s own rejection wording and only retrying a genuine
non-fast-forward rejection.

**Update**: A fourth review round caught a real gap in fix (2) above: the
`Gitprism-Source-Commit` trailer on dest's tip is trusted as the resume boundary
without checking that *this* clone's own source branch actually descends from it. A
second, divergent clone of source (e.g. one that hasn't fetched a commit another
clone already synced) would otherwise rebuild its own full snapshot on dest and
silently drop that already-synced content — a fast-forward ref update that's still a
real data loss. Fixed by requiring `source_tip` to be a descendant of the trailer's
commit (`Repository::graph_descendant_of`) before accepting it, treating "this clone
doesn't even have that object" (which a sibling clone's un-pushed source commit never
would be) the same as a confirmed non-ancestor — both refuse the sync with the same
message pointing at fetching the latest source history.

**Update**: Decided [decisions/0013](decisions/0013-repo-urls-optional-fall-back-to-env-vars.md)
— `[source].url`/`[dest].url` become optional in `.gitprism.toml`, falling back to
`GITPRISM_SOURCE_URL`/`GITPRISM_DEST_URL` when omitted, so a credential-bearing or
per-environment remote URL never has to be committed into source's own history. This
surfaced while starting dest→source: that direction needs somewhere to push its
result (source's own remote), which the config schema had never named.

**Update**: `sync`'s dest→source direction lands (decisions/0003, 0006, 0007, 0008,
0013). Per configured pair, after source→dest: fetch dest's tip, find the resume
boundary by scanning *source's own* history for the most recent
`Gitprism-Dest-Commit` trailer (a real scan, unlike source→dest's tip-only check —
source's tip moves for reasons that have nothing to do with dest→source), cherry-pick
every pending dest commit not already loop-prevented (`Gitprism-Source-Commit`
present) onto source's tip via `git2`'s `cherrypick_commit`, and push the result to
source's own remote — ff-only, same push/race-retry mechanics as source→dest. A real
conflict hard-stops the pair (decisions/0007): whatever cherry-picked cleanly is
still pushed, the conflict is reported with the exact commit/branch for
`gitprism resolve` (decisions/0008, still a stub) to act on later. `run` now runs
dest→source *before* source→dest per pair — source→dest's own refusal check
(`dest_resume_point`) needed a third recognition case (source's history already
carries a marker naming dest's tip exactly) so it stops treating dest's independent
content as unrecognized once dest→source has already reflected it in, which only
works if dest→source has already had its turn this run.

**Update**: Implementing that ordering surfaced a real, pre-existing bug: source→dest
built every pushed commit as a *full filtered snapshot* of that source commit's
entire tree, safe only because source was previously guaranteed a strict superset of
dest. Once dest→source can land content on source's tip ahead of an older,
not-yet-pushed source commit, that older commit's full-snapshot would silently
*regress* dest's independent content back out — and this isn't rare, it's the normal
case once both directions run against actively-developed repos. Decided
[decisions/0014](decisions/0014-source-to-dest-becomes-diff-based-and-can-conflict.md):
source→dest now applies each pending commit as its own filtered diff (via `git2`
diff + `apply_to_tree`, filtering excluded-path deltas *before* application, not
after) onto dest's growing chain tip, instead of a snapshot replace — behavior-
identical to the old approach for any linear history (every pre-existing test), but
correct once dest→source is in the mix. This supersedes
[decisions/0009](decisions/0009-push-race-refetch-and-recompute.md)'s claim that
source→dest has "no merge semantics at all": it can now genuinely conflict too, the
same real dest↔source content-divergence shape decisions/0007 already describes for
dest→source, and gets the identical hard-stop treatment.

**Update**: Code review caught three real bugs in the dest→source landing above, all
fixed, no new decisions needed: (1) a cherry-picked dest commit that merges to a true
no-op (its content already matched source) was skipped entirely without a marker
commit — since the resume boundary *is* the newest `Gitprism-Dest-Commit` trailer on
source's history (decisions/0003), this left that trailer stuck on an older dest oid
forever, permanently blocking source→dest from ever recognizing the real dest tip as
accounted for. Fixed by always building a marker commit, even a content-empty one —
unlike source→dest's own empty-commit rule (requirements/0001), that rule was never
meant to apply to this direction. (2) after a successful dest→source push, the local
checkout's own branch ref was force-moved directly, without touching the working
tree/index — left the checkout looking dirty relative to its own HEAD, and could
silently discard a locally-diverged commit on a retry (which rebuilds against a
freshly-*fetched* remote tip, not necessarily this checkout's local view). Fixed with
a dedicated `advance_local_source_branch`: verifies the move is a real fast-forward of
the branch's current local value first, and if that branch is the one actually
checked out, updates the working tree via a safe (non-forced) checkout instead of a
bare ref write. (3) `GITPRISM_SOURCE_URL`/`[source].url` was resolved unconditionally
at the top of `sync_pair_from_dest`, so a config that legitimately omits it (per
decisions/0013, valid whenever a pair never needs to push anything to source) still
failed the whole run even when nothing was pending. Fixed by resolving it lazily, only
at the point a push (or a retry's refetch) actually needs it.

**Implemented `gitprism resolve`** (decisions/0007, 0008), filling the gap those two
decisions left open. Settled first, in conversation: how the human tells gitprism a
resolution is done. Decided an explicit `--continue` flag
([decisions/0015](decisions/0015-resolve-real-git-cherry-pick-explicit-continue.md)),
matching git's own `rebase`/`cherry-pick`/`merge --continue` convention rather than
having the bare command guess start-vs-resume from `.git/CHERRY_PICK_HEAD` on its own.

`gitprism resolve <pair>` recomputes the exact same pending-dest-commit list `sync`
would build next (a new shared `pending_dest_commits` helper, factored out of
`sync_pair_from_dest`'s inline boundary/ancestor-check so the two can never disagree),
takes the oldest one, and drives a **real** `git cherry-pick` subprocess against it —
deliberately not `git2`, unlike every cherry-pick `sync` itself does (which stays
entirely in the object database and never touches the working tree). Decisions/0008
promises the human "100% standard git" conflict-resolution — real files, real
markers, `git add` — which only exists if the conflict is reproduced against the
actual working tree. A clean apply is finished immediately, no human needed; a real
conflict leaves ordinary conflict markers and stops (told apart from any other
subprocess failure by git's own exit-code convention: `1` conflict, everything else a
plain error).

Whichever way it applied, gitprism never trusts git's own auto-committed result — it
would carry whatever `user.name`/`user.email` this checkout's local git config has,
not gitprism's configured committer, and no `Gitprism-Dest-Commit` trailer. Finishing
means rebuilding the commit via `build_source_commit`, made `pub(crate)` so `resolve`
reuses the exact function `sync` itself calls: original author preserved, gitprism's
committer stamped, trailer appended (decisions/0003, 0010) — then pushed to source,
ff-only (decisions/0009), a single attempt rather than `sync`'s refetch-and-recompute
retry loop, since `resolve` is a rare, human-supervised path.

Scoped to dest→source's cherry-pick conflict shape only for now — source→dest's own
conflict (decisions/0014, a failed diff-apply rather than a cherry-pick) isn't wired
into `resolve` yet, tracked as a follow-up in decisions/0015's "Consequences".

A real subprocess conflict turned up a fixture-only gotcha worth remembering: building
a commit via `git2`'s `repo.commit()` moves the branch ref but does *not* by itself
keep the working tree/index in step with it — `sync`'s own test fixtures never needed
to care (its cherry-pick/diff-apply logic never touches the checkout), but `resolve`'s
real `git cherry-pick` subprocess refuses to run at all against a stale index
("your local changes would be overwritten"). Fixed in the test fixtures with a forced
`checkout_head` after each fixture commit; not a product bug, since real checkouts
built by actual `git` commands never have this problem.

**Update**: Code review caught three real bugs in `resolve`, all fixed, no new
decisions needed. (1) `resolve --continue` read `CHERRY_PICK_HEAD` and stamped/pushed
whatever commit it named without ever checking that commit was actually the pair's own
expected next pending dest commit — a cherry-pick a human started by hand (unrelated
to gitprism, or the wrong pair entirely) would get labeled with a `Gitprism-Dest-Commit`
trailer as if it were, silently corrupting resume/loop-prevention (decisions/0003) for
both directions from then on. Fixed by recomputing `pending_dest_commits` at the top of
`resolve --continue` too (using the current HEAD as source_tip — a conflicted or
not-yet-committed cherry-pick never advances HEAD, only `CHERRY_PICK_HEAD` records
which commit is being picked) and refusing to continue unless `CHERRY_PICK_HEAD`'s oid
matches `pending.first()` exactly. (2) A human resolving a real conflict by keeping
source's existing content outright (a legitimate resolution, discarding dest's incoming
change entirely) produces an empty merge result — git's own `cherry-pick --continue`
refuses to finish that without being told `--allow-empty`, which this code
misinterpreted as an unresolved conflict, reporting no conflicted paths and never
building the marker commit sync's own resume-trailer invariant requires even for a
no-op dest pick (decisions/0003, mirroring `sync`'s own no-op-cherry-pick rule). Fixed
two ways: the initial `cherry_pick` now always passes `--empty=keep` (git's flag for
exactly this, not accepted by `--continue`), and `cherry_pick_continue` tells a real
remaining conflict apart from an empty-but-resolved one by checking for unmerged paths,
finishing the latter by hand with `git commit --allow-empty` (which clears the
sequencer state exactly like a normal `--continue` would). (3) The local branch-ref
update in `finish` was documented as "a plain, non-forced local update" but actually
passed `force: true` with no check at all — a concurrent local ref move in that window
would have been silently overwritten, contrary to the stated safety guarantee. Fixed
by switching to `git2`'s `reference_matching` (an atomic compare-and-swap): the update
now only succeeds if the branch still names the exact commit gitprism's own cherry-pick
just produced, and fails loudly (`GIT_EMODIFIED`) otherwise instead of clobbering
whatever moved it.

**Update**: An end-to-end review — driving the built binary against real two-repo
fixtures rather than only the unit suite — found three real bugs in source→dest, all
fixed, no new decisions taken. Every one of them sits in the space
[decisions/0014](decisions/0014-source-to-dest-becomes-diff-based-and-can-conflict.md)'s
equivalence argument explicitly excluded ("any purely linear history — every existing
source→dest test"), which is also exactly what the test suite covered.

(1) **Binary files could never reach dest.** `apply_filtered_diff` built its diff with
default `DiffOptions`, so libgit2 emitted binary deltas with no payload and
`apply_to_tree` failed with `ApplyFail` — the same error code a genuine text conflict
produces, so a binary file was reported as a decisions/0007 conflict and the pair
hard-stopped, with no recovery path (`gitprism resolve` is dest→source only,
decisions/0015). Fixed with `show_binary(true)`.

(2) **Already-synced source commits were re-applied whenever dest's tip was an
independent dest commit** (a merged PR — the normal operating case of
[playbooks/0001](playbooks/0001-gitlab-pipeline-triggers.md)). `dest_resume_point`
answered two different questions with one value: "is dest's tip safe to build on?" and
"which source commits does dest already have?". Its independent-dest-commit case
returned the *graft point* as the revwalk boundary, so `pending_commits` re-yielded
every commit gitprism had already pushed. Where the patch re-applied cleanly this
silently duplicated content on dest (an already-synced `line1` became `line1\nline1`);
where it didn't, it was misreported as a conflict and the pair was bricked — every
later run failed identically, and `resolve` answered "nothing pending from dest".
Fixed by splitting the two questions: `dest_tip_is_accounted_for` keeps the tip-only
safety recognition unchanged, while the boundary now comes from `newest_source_marker`,
a real scan of dest's own history for the newest `Gitprism-Source-Commit` trailer
(decisions/0003), falling back to the graft only when dest carries no gitprism-written
commit at all. An unusable newest marker (absent from this clone's odb, or not an
ancestor of `source_tip`) refuses rather than falling back to an older one, which would
be the same bug with a wider blast radius. This also strengthens the divergent-clone
guarantee: a clone that never fetched the source commit dest was last synced from is
now refused even when dest's tip is an independent commit, where it previously pushed
its own divergent history onto dest.

(3) **A merge commit in source duplicated the merged content on dest.**
decisions/0014 specifies each pending commit is applied as its diff "against its
immediate parent, mainline for merge commits", but the revwalk has already applied the
side-branch commits individually by then, and `apply_to_tree` is patch application, not
a three-way merge, so a repeated add appends instead of no-op'ing: an ordinary
`git merge --no-ff` put `line1\nline1` on dest and reported success. Fixed with a
source-space cursor — each pending commit is diffed from the *previously examined*
pending commit, so the deltas telescope from the boundary with nothing repeated and
nothing skipped. Identical to `parent(0)` for linear history (so 0014's equivalence
argument still holds there), it preserves a hand-resolved "evil" merge's own content
(unlike skipping merge commits), and it needs no `parent_count` special-casing, so root
commits and octopus merges fall out for free. The cursor must advance across *skipped*
commits too — a loop-prevented commit's content came from dest and is already there, so
leaving the cursor behind would push dest's own content back at dest.

This is also why the same bug never existed on dest→source: `cherrypick_commit` is a
three-way merge, and three-way merging an identical change is idempotent.

**Open, not yet decided** (these need a conversation, not a patch):

* ~~decisions/0014's stated mechanism no longer describes the implementation, and its
  equivalence argument should be restated.~~ — resolved, superseded by
  [decisions/0016](decisions/0016-both-directions-merge-via-real-git-merge-tree.md):
  0014's original "diff against the commit's own parent" is correct as written once the
  merge is idempotent.
* ~~Should source→dest move from patch application to a real three-way merge over
  pre-filtered trees, matching dest→source's cherry-pick?~~ — resolved, see
  [decisions/0016](decisions/0016-both-directions-merge-via-real-git-merge-tree.md),
  which moves *both* directions to a real `git merge-tree`. Fix (3) left a known wart
  the cursor cannot avoid: when source's history interleaves two branches, the
  intermediate dest commit for whichever branch the walk emits second is a state that
  never existed on source (it temporarily removes the other branch's files, restored by
  the merge's own commit). The tip is always correct, but a conflict hard-stopping
  mid-chain can leave dest fast-forwarded *to* such a commit — verified: dest's tip
  ended up missing a file source had pushed one commit earlier. Three-way merge fixes
  both the duplication and the churn at the root; it also changes conflict detection
  from `ApplyFail` to `index.has_conflicts()`, and 0014's reason for filtering before
  applying is satisfiable by pre-filtering the trees instead.
* ~~Trailers are not pair-qualified: both marker scans accept any `Gitprism-*-Commit`
  trailer regardless of which branch pair wrote it, so dest branches merged into one
  another can hand a pair the other pair's marker.~~ — resolved, see
  [decisions/0019](decisions/0019-marker-scans-are-first-parent-only.md), which makes
  both scans first-parent-only rather than pair-qualifying the trailer itself.
* ~~`trailer_value` matches `Key: value` anywhere in a message rather than only in the
  final trailer block, so a commit message that merely *quotes* a trailer (a squash
  merge concatenating bodies, say) can poison the resume scan — verified: it stops the
  pair with "isn't an ancestor of dest's current tip", and that commit's content never
  reaches dest.~~ — resolved, see
  [decisions/0025](decisions/0025-authenticated-mapping-markers.md), which makes resume
  and loop-prevention trust only the single canonical final state block, authenticated
  by an HMAC over the commit itself; a quoted trailer can't produce a valid MAC, so it
  parses as ordinary text rather than a trusted marker.
* A file that already reached dest and is *later* added to `.gitprismignore` stays on
  dest forever; the diff model has no delta to filter. decisions/0004's "apply the
  current list at processing time" reads as though it should be scrubbed, which would
  need an explicit deletion commit since dest is fast-forward-only.
* `gitprism resolve` still doesn't cover source→dest's conflict shape
  (decisions/0015's tracked follow-up), yet `sync`'s own source→dest conflict message
  tells the operator to run it — and it answers "nothing pending from dest".

**Update**: Decided [decisions/0016](decisions/0016-both-directions-merge-via-real-git-merge-tree.md)
— both directions stop doing their own merge work and delegate to a real
`git merge-tree --write-tree` subprocess over pre-filtered trees, replacing
source→dest's non-idempotent patch application *and* dest→source's
`cherrypick_commit`. This closes two of the open questions above (decisions/0014's
wording, and the three-way merge question) and, in doing so, removes the cursor that
had just been introduced: with an idempotent merge, decisions/0014's original "diff
against the commit's own parent"
mechanism is correct as written, and the interleaved-branch churn plus the stranding
exposure both disappear.

The owner's decision rule drove it — "what git already does well should be done by
git, not reinvented", alongside "don't solve everything automatically, let an operator
do it". Prior art was checked first (their third rule) and is cited in 0016: josh's own
reverse-apply turns out to be a real `git2` three-way merge with a hard-error on
ambiguity, not patch application; jj gets idempotency from merge algebra (`A+(A-B)=A`,
documented as "what Git and Mercurial do"); Copybara and git-subtree both need a
working tree and both keep separate trailer bookkeeping; git's own docs treat patch
application as the fallback rather than the mechanism; and `git merge-tree --write-tree`
is git's non-experimental, no-working-tree plumbing for precisely this, already used in
production by GitLab's Gitaly for server-side merges. `git replay` was considered and
rejected — experimental, and it handles neither merge commits nor root commits.

Also filled a long-standing gap in [references/josh](references/josh.md): the "reverse
merge mechanics could not be confirmed from the docs" note is now answered from josh's
actual source, with permalinks, including the four open issue reports that live in that
same reconciliation path.

Consequence for [decisions/0002](decisions/0002-hybrid-git-backend.md): its "local
object-graph work — including the dest→source merge — goes through `git2-rs`" clause no
longer holds for the merge itself. `git2` keeps everything else local (revwalks, trailer
scans, tree construction and filtering, commit building, ancestry checks); only the
merge moves to the subprocess side. 0002's reason for choosing git2 over gix — that
gix's merge support was incomplete and "merge is core, not incidental" — is moot for the
same reason.

decisions/0016 is written as `status: draft` with no `verified` stamp: the decision is
the owner's, the write-up isn't, so it needs his review before it counts as settled.

**Update**: Decided [decisions/0017](decisions/0017-source-to-dest-mirrors-every-branch.md)
— the two directions no longer share one configured list. Prompted by the owner
spelling out the actual development workflow for the first time: feature branches are
created ad hoc off source's main, pushed to source, filtered and synced to dest,
merged into dest's main when finished, and that merge is what syncs back; source's
main also takes direct commits independent of any feature branch. decisions/0005's
symmetric shared-pairs-list model doesn't fit that — a static config can't track
branches created at an unpredictable rate with unpredictable names.

source→dest now discovers every branch on source at run time and mirrors each one
under its own name — no config entry, no renaming. dest→source keeps an explicit
configured list, simplified from `{source_branch, dest_branch}` pairs to plain branch
names, since there's nothing left to remap and only a small set of long-lived branches
(main, typically) legitimately need content ported back — feature branches are
transient and disappear once merged into dest's main. Branch deletion was raised and
explicitly decided against: gitprism never deletes a branch on either side, matching
the project's existing "don't auto-fix, fail loud" rule — a stale mirrored branch on
dest is left for an operator to clean up.

Only a lightweight prior-art check so far (git's own `refs/heads/*:refs/heads/*`
mirroring treats "every branch, same name" as the unremarkable default; gitprism still
needs its own enumeration step since each branch has to be filtered and merge-tree'd
per decisions/0016 before it can be pushed, unlike a raw mirror push) — not yet
checked with 0016's rigor against josh's own ref-handling. Flagged in 0017 itself as a
reason it isn't marked stable yet. No code has changed for this decision: config
schema, source→dest's discovery loop, and test reshaping are all still open, deferred
until the write-up itself is confirmed.

**Update**: Implemented decisions/0017. `Config.pairs: Vec<BranchPair>` is gone;
`Config.branches: Vec<String>` replaces it, TOML shape `branches = ["main", "release-2.0"]`
in place of `[[pairs]]` blocks. `setup` grafts every name in that list the same way it
grafted pairs before — `graft_pair` is now `graft_branch`, keyed by a plain string.
`sync::run` no longer loops "per pair, both directions" — it runs dest→source for every
branch in `config.branches` first, *then* discovers every local branch git2 reports on
source (`repo.branches(Some(BranchType::Local))`, sorted for deterministic order) and
runs source→dest for each one found, config entry or not. `sync_pair_to_dest`/
`sync_pair_from_dest` both take a plain `branch: &str` now instead of a `&BranchPair`.
`gitprism resolve`'s CLI argument was renamed `pair` → `branch` to match (its own
`config.pairs.find(source_branch == ...)` lookup is now `config.branches.find(...)`) —
not called for by the concrete task list, but `BranchPair`'s removal left nothing else
for "pair" to mean.

One real gap surfaced only once the end-to-end tests were written, not foreseen by the
write-up itself: source→dest's existing "refuse to build on a dest tip we don't
recognize" safety check (decisions/0009) assumed a same-named dest branch always
already exists — true for every pair `setup` had grafted, false for a brand-new branch
discovered by decisions/0017 that dest has never seen at all. Fetching a nonexistent
dest ref just fails, which isn't the right shape for "nothing to be unsafe about yet."
Fixed with a new `git::remote_ref_exists` (a real `git ls-remote --exit-code` check,
run before deciding whether to fetch at all): when dest genuinely has no branch by this
name yet, source→dest seeds its chain from the nearest `Gitprism-Dest-Commit` trailer
already reachable in the new branch's own ancestry (inherited from whatever branch it
was created from, typically one `setup` grafted) instead of from a dest ref that isn't
there — no fetch needed for that content either, since it's the literal parent object
of some ancestor commit already sitting in source's own object database.

Added seven end-to-end tests in `commands::sync`'s style (real on-disk source/dest
repos, driving the public `run()` entry point) and two in `git`'s: one branch that gets
mirrored to dest with zero config entry and its excluded path still stripped
(`run_mirrors_an_ad_hoc_source_branch_with_no_config_entry`); one confirming dest→source
never reflects a non-configured branch's independent dest content back into source
— asserted via source→dest's own pre-existing safety refusal correctly firing on a
branch nothing will ever bring back into "recognized" state
(`run_does_not_pull_back_independent_content_from_a_non_configured_branch`); and
`git::remote_ref_exists`'s own true/false cases. Every existing pair-shaped test was
reshaped rather than rewritten from scratch — `BranchPair { source_branch, dest_branch }`
constructions became a plain `&str`, `[[pairs]]` TOML literals became `branches = [...]`
placed *before* any `[section]` header (TOML scopes a bare key to whichever table
preceded it, so the config shape sketched when this decision was made — `branches`
listed after `[dest]` — silently nested it inside `Dest` and dropped it every time
during the actual TDD pass; corrected here without changing the field itself).

`cargo test`: 82 passed, 0 failed. `cargo clippy --all-targets`: clean. `cargo fmt
--check`: clean. decisions/0017's own frontmatter is untouched (`status: draft`) —
same precedent decisions/0016 set: implementing the code doesn't settle the owner's own
review of the write-up.

## 2026-08-17

**Update**: Manual testing against `sync.rs` surfaced two of decisions/0017's own
deferred "deletion-adjacent edge cases," with opposite correct answers. Decided
[decisions/0018](decisions/0018-branch-deletion-failure-modes.md): (1) a
round-tripped branch (`config.branches`) whose dest ref has been deleted is a genuine
error — `sync_pair_from_dest` fetched it unconditionally and let git's own raw
"couldn't find remote ref" text leak through as an unhelpful, run-aborting failure;
now checked with `git::remote_ref_exists` first (the same idiom `sync_pair_to_dest`
already uses for a mirror-only branch's first sync) and failed loudly with a clear,
gitprism-authored message instead. (2) a mirror-only (discovered, unconfigured)
branch whose dest ref has been deleted *after* being merged into a round-tripped
branch via an ordinary PR is expected, routine cleanup, not something to resurrect —
previously indistinguishable from "never synced yet," so `sync_pair_to_dest`
unconditionally rebuilt and repushed it every run, undoing the cleanup.

Prior art checked before choosing how to tell the two cases apart: GitLab's own
push-mirror feature documents this exact asymmetry as intentional product behavior
("When a branch is merged into the default branch and deleted in the source
project, it is deleted from the remote mirror on the next push. Branches with
unmerged changes are kept." —
[GitLab docs](https://docs.gitlab.com/user/project/repository/mirror/push/)); and
git-trim ([foriequal0/git-trim](https://github.com/foriequal0/git-trim)), a real
tool built around exactly this "merged vs. stray" classification for local
branches, does it with no persisted state at all — recomputed from the object graph
every run — and explicitly content-based rather than oid-ancestry-based, since it
"can detect common merge styles such as merge with a merge commit, rebase/ff merge
and squash merge," the last of which leaves no ordinary ancestor relationship to
check. Case 2's fix reuses exactly that shape: for each landing branch in
`config.branches`, compute `merge_base(branch_tip, landing_tip)` in source's own
history and run the same `git merge-tree` primitive decisions/0016 already uses
(base = merge-base tree, ours = landing's tree, theirs = branch's tip tree); if the
result is clean and equals landing's tree unchanged, the branch's content is already
fully present there and its missing dest ref is left alone rather than recreated.

decisions/0018 is written as `status: draft` with no `verified` stamp — same
precedent as 0016/0017: the decision is the owner's, the write-up isn't, so it needs
his review before it counts as settled.

**Implemented decisions/0018.** `sync_pair_from_dest` (`src/commands/sync.rs`) now
calls `git::remote_ref_exists` before its dest fetch and `anyhow::bail!`s a clear,
gitprism-authored message naming the branch when it comes back `false`, instead of
calling `git::fetch` unconditionally and letting git's own raw "couldn't find remote
ref" subprocess error abort the run. `sync_pair_to_dest`'s `!dest_ref_exists` branch
now calls a new `already_merged_into_a_landing_branch` helper — for each branch named
in `config.branches`, compute `merge_base(branch_tip, landing_tip)` in source's own
history and run the same `git merge-tree` primitive decisions/0016 already uses (base
= merge-base tree, ours = landing's tree, theirs = branch's tip tree); a clean merge
whose result equals landing's tree unchanged means the branch's content is already
fully present there — before falling through to the existing rebuild-and-push
behavior, and returns early (logging, not erroring) the moment it finds a match.

Writing the test for Case 2 surfaced a real, pre-existing, already-logged gap
(above, "Trailers are not pair-qualified"): a first draft of the test simulated a PR
merge as a genuine two-parent git commit naming gitprism's own mirrored commit for
the feature branch as the second parent — realistic, but it folded that commit's own
`Gitprism-Source-Commit` trailer into the round-tripped branch's ancestry, which made
`newest_source_marker`'s unrelated, already-known "accepts any `Gitprism-*-Commit`
trailer regardless of which branch wrote it" gap misidentify the *feature* branch's
own commit as the round-tripped branch's resume boundary, wrongly failing the
round-tripped branch's own sync with "isn't at a point this clone can safely build
on." Not a decisions/0018 bug — worked around in the test fixture with a
single-parent commit (the same tree, without the second parent), since a squash-merge
PR is just as realistic a fixture and doesn't touch the unrelated gap at all.

A second case the decision's first draft didn't anticipate, caught by the
pre-existing `run_mirrors_an_ad_hoc_branch_with_no_commits_of_its_own` regression
test still needing to pass: a brand-new branch with zero commits of its own is
trivially "already merged" into whatever landing branch it was cut from (their trees
are identical, since nothing has diverged yet from either side) — which would have
wrongly suppressed decisions/0017's own guarantee that even a zero-commit branch
still gets its first mirror created. Fixed by skipping a landing branch entirely when
`branch_tip` equals its own `merge_base` with that landing branch — there's nothing
to have been merged or cleaned up if the branch never diverged from it in the first
place; this guard is now written into decisions/0018's own "Consequences" section
too.

Four new tests in `commands::sync`: one for Case 1 (deleting a round-tripped branch's
dest ref via `repo.find_reference(...).delete()`, after moving the bare dest repo's
own `HEAD` elsewhere first since git2 refuses to delete a bare repo's current `HEAD`
branch, and confirming sync fails with gitprism's own "out of sync" message rather
than a raw `git fetch` failure); one driving the full three-sync-run sequence Case 2
describes (mirror a feature branch, merge it into dest's main via a real
single-parent commit as a squash-merge PR stand-in, let dest→source reflect that
merge back into source, delete the feature branch's dest ref, then confirm a third
sync does *not* recreate it); one confirming a genuinely unmerged remainder
(simulating a squash merge that only captured part of the branch, leaving a second
file behind) still gets rebuilt and pushed normally — this one already passed before
any code changed, serving as the regression guard for the fall-through path; and the
pre-existing zero-commit-branch regression test above, unmodified, now also proving
the merge-base equality guard.

`cargo test`: 86 passed, 0 failed. `cargo clippy --all-targets`: clean. `cargo fmt
--check`: clean.

**Update**: Decided [decisions/0019](decisions/0019-marker-scans-are-first-parent-only.md)
— resolves the "trailers are not pair-qualified" entry above, which
decisions/0018's own Case 2 test had already run into and worked around (its
test body explicitly avoided a real two-parent merge for exactly this
reason). Reproduced directly: mirror a feature branch to dest
(decisions/0017), merge its dest tip into a round-tripped branch's dest tip
via a real, two-parent `git merge` (not decisions/0018's squash-shaped
single-parent stand-in), and the round-tripped branch's own dest→source sync
— run in the same invocation right after — has `newest_source_marker` walk
into the merged-in branch's own `Gitprism-Source-Commit`-bearing commit
(reachable via the merge's second parent) before ever reaching the
round-tripped branch's own boundary, returning a source-space oid the
round-tripped branch never descends from and hard-stopping the whole sync
with "isn't at a point this clone can safely build on" — a false refusal,
not a real one.

Fixed with `Revwalk::simplify_first_parent()` (confirmed against the
installed `git2 = "0.21.0"`) in both `newest_source_marker` and
`newest_dest_marker`: git's own `--first-parent` history-simplification
mechanism, so a merge commit's non-first parents (where a merged-in branch's
own commits live) are never reachable by either scan at all. Documented,
not engineered around: this assumes the tracked branch stays first-parent
of its own merges — true for GitHub/GitLab/Azure DevOps' "merge PR" button
and for `git merge` run from the target branch, not for a merge performed
the other way around.

**Implemented decisions/0019.** Both `newest_source_marker` and
`newest_dest_marker` (`src/commands/sync.rs`) now call
`revwalk.simplify_first_parent()` alongside their existing `push`/
`set_sorting` calls; their doc comments were rewritten to explain why the
walk is first-parent-only now instead of full-ancestry, and to name
decisions/0019's documented limitation (the tracked branch must stay
first-parent of its own merges).

New regression test,
`run_ignores_a_merged_in_branchs_own_trailer_when_resuming_after_a_real_merge`:
mirrors a feature branch to dest (decisions/0017), merges it into a
round-tripped `main` on dest via a real two-parent commit (main first,
feature-x's own gitprism-authored mirror commit second — decisions/0018's
own fixtures deliberately used a single-parent stand-in instead, exactly to
avoid this), then runs `sync` again. Confirmed to fail before the fix with
the false "isn't at a point this clone can safely build on" refusal this
decision's Context section traces in detail, and to succeed after it, with
dest's `main` left unmoved (it already carries everything source has) and
source's `main` correctly carrying feature-x's content via dest→source.

decisions/0018's own two test fixtures that had explicitly worked around
this gap (their comments said so) had their comments updated to point at
the new test and at decisions/0019 rather than describe an open gap that no
longer exists — their fixtures themselves are unchanged, since each still
means to exercise its own decision in isolation.

`cargo test`: 87 passed, 0 failed — no regressions in the existing
multi-parent-merge tests
(`run_does_not_duplicate_a_no_ff_merges_content_on_dest`,
`run_carries_a_merge_of_two_diverged_source_branches_to_dest_exactly_once`),
decisions/0018's own Case 1/Case 2/fall-through tests, or
`newest_dest_marker`'s "always finds setup's own graft commit" guarantee —
all of those already keep the tracked branch as first parent of its own
merges. `cargo clippy --all-targets`: clean. `cargo fmt --check`: clean.

## 2026-08-18

**Fixed a real bug in decisions/0018's Case 2 check**, documented as an
addendum to [decisions/0018](decisions/0018-branch-deletion-failure-modes.md)
rather than a new decision — the design itself ("content-based, via
`git merge-tree`, checked against a landing branch's current tip") was
already right; the code just compared the wrong trees.
`already_merged_into_a_landing_branch` ran its three-way merge over raw,
unfiltered source-side trees, while every other cross-side content
comparison in `sync.rs` (`build_pending_dest_tip` in particular) filters
through `filter_tree`/the current exclude-list first, since dest only ever
sees the filtered subset of source (decisions/0004, 0011). A mirror-only
branch's own commit touching an excluded path (`.gitprismignore`) alongside
an ordinary mirrored change — routine in a source-is-a-superset repo — made
the raw `theirs` tree carry content the landing branch's raw `ours` tree
never received and never will, so the merge came back clean but unequal to
`ours`, and the function wrongly concluded "not merged." `sync_pair_to_dest`
then resurrected the branch on dest every single run, undoing the PR's own
cleanup — not an edge case, but the ordinary case for any project that
excludes anything.

Fixed by filtering `base_tree`, `landing_tree`, and `branch_tree` through
`filter_tree` before the merge, using the same `exclude_list`
`sync_pair_to_dest` already loads once per run — passed in as a new
parameter rather than reloaded. No new state, no second filtering mechanism.

New regression test,
`run_does_not_resurrect_a_mirror_only_branch_merged_except_for_excluded_paths`:
same fixture shape as decisions/0018's own Case 2 test, with
`.gitprismignore` on `main` excluding `secret.txt` and `feature-x`'s own
commit touching both `feature.txt` and `secret.txt` together. Confirmed to
fail against the pre-fix code (third sync recreated `feature-x` on dest) and
pass once the fix landed.

`cargo test`: 88 passed, 0 failed. `cargo clippy --all-targets`: clean.
`cargo fmt --check`: clean.

## 2026-08-18 (later)

**Drafted [decisions/0020](decisions/0020-sync-status-output-is-a-pinned-progress-display.md)**:
`sync`'s status output (five plain `eprintln!` call sites, all in
`src/commands/sync.rs` — confirmed via grep that `setup`/`resolve` have
nothing equivalent) becomes an `indicatif`-backed display, following
Gradle's own rich/plain console duality: a pinned overall progress bar plus
current-step line at the bottom, completed branch-operations scrolling
above as colored, scannable summary lines (green/yellow/red for
done/skipped/error; cyan for round-tripped branch names vs. plain for
decisions/0017's mirror-only ones; explanatory text demoted to a note line,
Cargo's convention), with the bar's total computed upfront — source's branch
list read once before either sync phase starts, not discovered mid-run — and
a full plain-text fallback whenever stderr isn't a terminal (the CI case
`design/playbooks/0001` already documents). Dimming the mirror-only majority
was considered and rejected: it borrows a "de-emphasize" meaning that
doesn't fit (they're decisions/0017's normal, zero-config case, not a lesser
one) and reads worse on a fast scan than a plain line. Purely a
presentation-layer decision — no change to merge/push/conflict logic, and no
existing regression test asserts on stderr text. Not yet implemented.

## 2026-08-18 (later still)

**Drafted [decisions/0021](decisions/0021-setup-accepts-a-clean-clone-of-dest.md)**:
raised by the project owner — `git clone <dest-url> source && cd source &&
gitprism setup` is a plausible, arguably more natural bootstrap sequence than
the one `setup` currently requires, but it's rejected outright today, since a
plain clone always leaves a local branch checked out and `setup`'s precondition
(decisions/0012's "completely empty repo, no branches, no commits") is an
unconditional gate. Resolved by narrowing that gate: a local branch is now
accepted if it's in `config.branches` *and* its tip is identical (by oid) to a
fresh fetch of dest's own current tip for that name — reusing setup's existing
fetch-everything-upfront pass, no new fetch mechanism. Anything else (an
unrecognized branch name, detached HEAD, or a local branch whose tip diverges
from dest's, including a previous `setup` run's own graft commit sitting one
commit ahead) still hard-fails exactly as before. Amends decisions/0012's
Consequences rather than replacing them. Not yet implemented — `setup.rs`'s
precondition check, its ordering relative to config parsing, and
`rollback_branches`' reset-vs-delete distinction for pre-existing branches all
still need to change; no code written yet.

## 2026-08-18 (later still)

**Drafted [decisions/0022](decisions/0022-setup-gains-an-interactive-first-run-wizard.md)**:
raised by the project owner — when `setup`'s config file doesn't exist yet,
prompt for it interactively instead of just failing. Settled through
conversation: the wizard asks for dest's URL (prefilled from an existing
`origin` remote — the decisions/0021 clone-first case), branches (`git
ls-remote --heads` against dest, `main`/`master`/`develop`/`release*` sorted to
the top, plus a manual free-text catch-all, since dest can have far more
branches than fit on one screen), source's URL (skippable per decisions/0013),
and committer identity (prefilled from local git config) — then offers to
repoint (or add) the local `origin` remote to source's URL, since this
checkout is source going forward. A missing config with no attached terminal
(checked via `console::user_attended()`) still hard-fails exactly as today.
Prior-art check: `dialoguer` (same vendor family as `console`/`indicatif`,
already dependencies) has no filtering on its `MultiSelect`; `inquire` does
(type-to-filter plus page size), which is the actual feature needed once dest
has more branches than fit on screen — chosen over staying in the existing
vendor family for that reason specifically. Not yet implemented — no code
written, no new dependency added yet.

## 2026-08-18 (yet again)

**Implemented decisions/0021**: config is now parsed before `setup.rs`'s
precondition check runs (the check needs `config.branches` to recognize
expected branch names), and the old single `has_existing_branches ||
repo.head().is_ok()` gate is replaced with a narrower one folded into the
existing "fetch every branch's dest tip before writing anything" loop, no
second fetch pass. A detached HEAD, or any local branch whose name isn't in
`config.branches`, still hard-fails with the same message as before. A local
branch that is in `config.branches` may now already exist, provided its tip
is identical to a fresh fetch of dest's own current tip for that name;
otherwise setup hard-fails with `"gitprism setup: source's local branch
{branch:?} already has content that doesn't match dest's current tip —
refusing to graft over independent history"`. `graft_branch` needed no
change at all — confirmed `repo.commit(Some(refname), ...)` already enforces
fast-forward-from-current-tip itself (libgit2's `update_ref` requires the
first parent to be the ref's current target when the ref already exists),
which is exactly a no-op graft onto a verified-matching pre-existing branch.

`rollback_branches` now works off a `TouchedBranch` list carrying, per
branch, `original_oid: Option<Oid>`, and resets a pre-existing branch back
to its original oid instead of deleting it, while a branch setup created
fresh this run is still deleted, exactly as before — threaded through both
the commit-phase and checkout-failure rollback call sites.

New tests: `run_succeeds_against_a_pre_existing_branch_matching_dests_tip`
(a local branch already sitting at exactly dest's fetched tip — the "clean
clone" case — grafts normally, same assertions as the original happy-path
test), `run_fails_loudly_when_a_pre_existing_branch_diverges_from_dests_tip`
(a local branch with real independent history under a configured name hard
fails, naming the branch and dest's tip in the message), and
`run_rolls_back_a_pre_existing_branch_to_its_original_tip_when_a_later_branch_fails`
(two configured branches, one pre-existing and matching dest's tip, the
other forced to fail its ref write via the existing lock-file trick —
confirms the pre-existing branch survives at its original oid, not deleted
and not left on the graft commit, while the branch this run would have
newly created is not left behind). All pre-existing tests kept their
original intent unchanged, including
`run_fails_loudly_against_a_non_empty_source_repo`, which still hard-fails
because its `"unrelated"` branch name isn't in config.

`cargo test`: 111 passed, 0 failed. `cargo clippy --all-targets`: clean.
`cargo fmt --check`: clean.

## 2026-08-18 (still going)

**Drafted [decisions/0023](decisions/0023-setup-adopt-flag-merges-dest-into-real-independent-history.md)**:
surfaced by actually running decisions/0021's build against the project
owner's real GitLab repo (`~/work/catenax-connector`) — it hard-failed, and
diagnosis showed why: that repo isn't a clone of dest at all (`origin` is
source's own GitLab URL), has real independent commits on `main` predating
any of this, and carries two other local branches (`ai-setup`, `backup`) not
in `config.branches`. Neither decisions/0006's single-parent graft nor
decisions/0021's identical-to-dest check has any way to express "this history
already existed independently before dest was involved."

Resolved through conversation: a new `--adopt` flag lets a configured
branch's real independent history merge with dest instead of hard-failing,
via the same `git merge-tree --write-tree` primitive decisions/0016 already
uses for both sync directions (base = git's empty tree, since no common
ancestor exists by construction; ours = the branch's own tree; theirs =
dest's tip) — clean merges get `.gitprism.toml`/`.gitprismignore` inserted
and commit with two parents (branch's own previous tip first, dest's tip
second, ordinary `git merge` convention), a real conflict hard-stops per
decisions/0007, naming the paths, with no `-X ours`/`-X theirs`
auto-resolution — the project owner's own answer. `--adopt` requires
`HEAD` to already be on the branch being adopted (no forced checkout, no
moving `HEAD`), and only ever affects that one branch. Separately amends
decisions/0021: setup no longer enumerates every local branch and requires
each to be in `config.branches` — it now only ever looks at branches
actually named there, so `ai-setup`/`backup` are left alone entirely, per the
project owner's explicit answer, rather than blocking the run just for
existing.

Prior art backing the shape, both already in this project's own references:
`git subtree add`'s actual primary use case is merging external history into
an *already-existing* repo (decisions/0006 had only followed its "graft onto
emptiness" shape until now); `git merge --allow-unrelated-histories` is git's
own precedent for gating a no-common-ancestor merge behind an explicit flag
rather than inferring intent — directly justifying `--adopt` as an opt-in
rather than auto-detected behavior.

Left deliberately open: what an operator does after `--adopt` hard-stops on
a conflict. No `resolve`-equivalent exists for this one-time case yet — for
now the hard-stop message points at completing a real
`git merge --allow-unrelated-histories` by hand and stamping
`Gitprism-Dest-Commit` themselves, since every other command only depends on
that trailer's presence, not on how the commit was produced. Not yet
implemented — no code written.

## 2026-08-18 (once more)

**Status audit, no design change**: decisions/0016 through 0021 were all
sitting at `status: draft` with no `verified` stamp despite each having its
own "Implemented decisions/00XX" entry above and a matching commit
(`48068ca`, `ae601b5`, `ff74994`, `d774484`, `bf95ae1`, `bde40ab`) — confirmed
by cross-checking git log against `src/`: `git::merge_tree` is live in
`sync.rs` (0016), branch discovery/mirroring and the deletion checks are in
place (0017, 0018), both marker scans call
`Revwalk::simplify_first_parent()` (0019), the `indicatif` progress display
is wired into `sync` (0020), and `setup.rs`'s precondition check is the
narrowed per-branch oid comparison (0021). decisions/0022 and 0023 were left
at `draft`, correctly — neither `dialoguer`/`inquire` nor an `--adopt` flag
exists anywhere in `src/` or `Cargo.toml` yet, matching their own "Not yet
implemented" log entries above. Flipped 0016-0021 to `status: stable` with a
`verified: [{ by: "human:michael.blank@evia.de", at: 2026-08-18T00:00:00Z }]`
stamp, same shape 0001-0015 already use — the project owner confirmed this
counts as his review, having used/exercised each through today's check.

## 2026-08-18 (yet once more)

**Revised decisions/0023**, replacing the `--adopt`-flag draft above before
any of it was implemented. Talking through the design, the project owner
pushed back on the flag itself: "I can create a new folder, run git init,
create a config and then run gp setup... where is the difference if my local
state is the same as on dest for the branches configured?" Tracing what
`graft_branch` actually does confirmed the point — decisions/0021 already
works by reusing that one function unchanged, because libgit2's
first-parent-must-match-current-ref-target check passes trivially when local
tip equals dest tip. Empty repo, clean clone of dest, and real independent
history aren't three cases needing three mechanisms; they're one
reconciliation operation (merge-base, then `merge_tree`) with three points on
a spectrum.

decisions/0023 now generalizes 0021's oid-equality precondition into a real
merge-base check (`repo.merge_base`, already used elsewhere in `sync.rs`'s
`graft_point` and `already_merged_into_a_landing_branch`): a merge-base
existing means reconcile via decisions/0016's `merge_tree` primitive into a
real two-parent commit, hard-stopping on any real conflict per decisions/0007
exactly as before; no merge-base at all is a permanent, unconditional
hard-fail with no flag to bypass it. Asked directly whether to keep any
override for the one edge a clean merge-tree result can't catch — two
unrelated trees with zero overlapping paths merging silently with no
conflict to hard-stop on — the project owner's answer removed the override
question entirely: "If the history is unrelated fail, no flag to work around
it." Combining truly unrelated histories is left to real git, deliberately,
before `setup` ever runs again.

Superseded, not just amended: 0021's mechanism becomes a special case of
0023's general rule rather than a separately-implemented precondition.
Renamed the file from
`0023-setup-adopt-flag-merges-dest-into-real-independent-history.md` to
`0023-setup-reconciles-pre-existing-branches-via-merge-base.md` to match.
Still not yet implemented — no code written; still needs a subagent-delegated
TDD implementation, independent review, and explicit go-ahead before
committing, matching how decisions/0021 was actually built.

## 2026-08-18 (and once more)

**Implemented decisions/0023.** Delegated to a subagent with a detailed
TDD-first spec covering the merge-base generalization, the two-parent commit
ordering, the new "no history in common" hard-fail wording, and the subtle
test-suite consequence that an unconfigured local branch (`ai-setup`,
`backup`) must now be *invisible* rather than blocking, which flips the
expectation of the old `run_fails_loudly_against_a_non_empty_source_repo`
test entirely. `cargo test`/`clippy`/`fmt` all came back clean from the
subagent; independently re-ran all three myself and read the full diff by
hand (`src/commands/setup.rs` only, as instructed) before trusting it.

While reviewing, tested a scenario decisions/0023 never actually considered
when drafted: running `setup` a second time against its own prior graft
output. It should have hard-failed (decisions/0021's own stated consequence:
"a repo that already had `gitprism setup` run against it once still
hard-fails... re-running setup remains unsupported") but instead silently
succeeded — a prior graft's parent already *is* dest's old tip, so the new
merge-base generalization found a real merge-base and happily merged dest's
newer tip in, producing a second commit with no error at all. Confirmed this
directly with a throwaway probe test before raising it (also recovered
`setup.rs` from a self-inflicted `git checkout --` mishap mid-review — no
work was actually lost, since the full file had just been read).

Asked the project owner how to handle it: hard-fail on setup's own graft, or
accept idempotent re-merging. Chose the hard-fail, matching decisions/0021's
original guarantee. Added a TDD-first test
(`run_fails_loudly_when_a_pre_existing_branch_is_setups_own_prior_graft`) and
the fix: `setup` now recognizes a pre-existing branch's tip already carrying
a `Gitprism-Dest-Commit` trailer (decisions/0003 — the same bookkeeping every
other command already trusts) and hard-fails before the merge-base question
even arises, since a prior graft's parent always has one. `sync.rs`'s private
`trailer_value` helper became `pub(crate)` so `setup.rs` could reuse it
rather than duplicating trailer parsing. Updated decisions/0023's Decision,
Why, and Consequences sections to document this as case 2 of the reconciled
rule, not just a code-level patch.

Final state: 114 tests passing (up from 113 pre-0023), `cargo clippy
--all-targets` clean, `cargo fmt --check` clean. Not yet committed — pending
the project owner's review of the working tree.

## 2026-08-18 (again)

**Fixed a bug**, not a new decision: right after `gitprism setup`, `git status`
showed `.gitprism.toml` and `.gitprismignore` staged for deletion whenever the
first configured branch was a pre-existing branch (decisions/0021's clean-clone
case, or decisions/0023's merge-reconciliation case) rather than one setup
created fresh. Root cause: `graft_branch`/`merge_branch` force-move the branch's
ref straight to the new commit via a plumbing `repo.commit`, bypassing the
index entirely; by the time `checkout_branch` ran, HEAD already resolved to
that same commit, so libgit2's checkout — which defaults its conflict/dirty
baseline to HEAD's current tree — saw baseline and target as literally the same
tree object and concluded nothing needed writing. Any path the graft/merge
added that wasn't already on disk (the control files always; for a real
decisions/0023 reconciliation, potentially any dest-only file too) landed in
HEAD's tree but never in the index or working tree.

Wrote a failing test first
(`run_leaves_the_index_in_sync_with_head_for_a_pre_existing_first_branch`),
confirmed it reproduced only with a *real* prior checkout in place (a bare ref
move isn't enough — `run_succeeds_against_a_pre_existing_branch_matching_dests_tip`
never caught this because it never checks out anything first). Fixed
`checkout_branch` to detach HEAD to the branch's actual pre-run tip (or an
unborn scratch ref, reusing `rollback_branches`'s existing trick, for a branch
setup just created) before calling `checkout_tree`, so checkout's baseline
reflects what was really on disk instead of degenerately matching the target;
HEAD lands back on the branch afterward. Ruled out `.force()` first — git2's own
bundled examples hit this same "force is required to make the working
directory actually get updated" quirk after moving a ref directly — but it
silently overwrote the untracked-file-collision case
(`run_fails_loudly_instead_of_overwriting_a_conflicting_untracked_file`), which
must stay a hard error.

Added a second test
(`run_checks_out_a_dest_only_file_from_a_real_reconciliation_not_just_the_control_files`)
proving the fix isn't control-file-specific: a genuinely new dest-only file
introduced by a decisions/0023 merge reconciliation is now correctly
materialized too. Corrected decisions/0021's Consequences section, which had
asserted (incorrectly) that this case was already handled.

Final state: 116 tests passing (up from 114), `cargo clippy --all-targets`
clean, `cargo fmt --check` clean.

## 2026-08-18 (a third time)

Real-world bug report against a build of `52fe184` (decisions/0023): running
`gitprism sync` on a repo `gitprism setup` had just grafted failed with "no
Gitprism-Dest-Commit trailer found anywhere in source's history — has
`gitprism setup` been run for this pair?" while syncing a branch named
`ai-setup` — coincidentally the exact stray-branch name `setup.rs`'s own
doc-comment uses as an example of a branch `config.branches` never mentions.

Traced to decisions/0017's own flagged-but-unverified assumption: source→dest
discovers and mirrors every local branch on source, and for one with no dest
ref yet, reads its boundary off the nearest `Gitprism-Dest-Commit` trailer in
its own first-parent history (`newest_dest_marker`) rather than fetching
anything to check against. That trailer only exists if the branch descends
from something `gitprism setup` grafted or merged. `ai-setup` predated
`setup` and was never named in `config.branches`, so it never got one —
genuinely unrelated history, not a broken setup. The bail aborted `sync`
entirely, including every other branch's own dest→source/source→dest work.

Drafted decisions/0024: initially proposed skipping the branch with a warning
(decisions/0018-style), but reconsidered — decisions/0023 already treats the
identical shape of problem ("no merge-base with dest at all") as a permanent
hard-fail during `setup`, not a silent no-op, and `sync` discovering the same
thing later shouldn't reach a different answer. Revised to a hard stop
(decisions/0007) reported through the `Reporter` machinery decisions/0020
built for every other outcome, mirroring the existing real-conflict code
path: `reporter.complete(Outcome::Error, ...)`, `reporter.finish()`, then
`anyhow::bail!`.

Implemented and then re-reconsidered against real output. Two problems
surfaced: `run()` wraps every `sync_pair_to_dest` call in
`.with_context(|| format!("syncing {branch:?} source -> dest"))?`, so the
hard-fail's `anyhow::bail!` propagated straight through it — `main`'s default
`Result` printing then showed the identical detail text twice (once as the
`Reporter`'s own line, once as a bare `Error: syncing "ai-setup" source ->
dest` / `Caused by:` chain whose wrapped continuation lost its indent in a
real terminal), and the hard stop aborted every other branch too, including
every properly round-tripped one, over a branch nobody had ever named in
`config.branches` in the first place.

Revised decisions/0024 a second time: matches decisions/0018's own Case 2
precedent instead of decisions/0023's — a mirror-only branch surprise gets a
skip-with-note (yellow, reusing the existing `Outcome::Skipped` rather than
adding a fourth variant), not a hard stop; decisions/0023's precedent is
about a branch `config.branches` itself names, not one decisions/0017 merely
discovered. `sync_pair_to_dest`'s `!dest_ref_exists` branch now calls
`reporter.complete(Outcome::Skipped, ...)` then `return Ok(());` on finding
no marker — no `Err`, so nothing for `run()`'s `.with_context` or `main`'s
printer to duplicate, and the run continues past it. `config.branches`' own
two call sites into the same marker scan (`dest_tip_is_accounted_for`,
`pending_dest_commits`) keep their hard-fail, unaffected. Renamed the
decision file from "...hard-fails-a-mirror-only-branch-with-no-dest-ancestry"
to "...warns-and-continues-past-a-mirror-only-branch-with-no-shared-history"
to match. Code fix delegated to a sub-agent, reviewed directly afterward —
not yet marked stable, pending the user's final confirmation.

Rebuilt and ran the real binary: the reused `Outcome::Skipped` printed the
literal word "skipped", indistinguishable on a fast scan from decisions/0018's
genuinely benign "already merged, cleaned up" skip sitting in the same run.
Those aren't the same thing — one is a one-time no-op, the other recurs every
run until an operator acts on it. Revised decisions/0024 a third time: added
a new `Outcome::Warning` (yellow, same color as `Skipped` — decisions/0020
has no fourth color to spend — but its own `"warning"` label) instead of
reusing `Skipped`, which decisions/0024's second draft had explicitly
deferred until "a real case shows `Skipped`'s existing meaning is actually
inadequate" — this was that case. `sync_pair_to_dest`'s no-marker branch now
reports `Outcome::Warning` instead of `Outcome::Skipped`; every existing
`Skipped` call site is unchanged. Code change delegated to a sub-agent again,
reviewed directly afterward — still not marked stable, pending the user's
final confirmation.

Revised decisions/0024 a fourth time: `Outcome::Warning` renders magenta
instead of reusing `Skipped`'s yellow — the user asked for the two to be
visually distinct, not just distinct in label. Extends decisions/0020's
green/yellow/red/cyan palette with a fourth color rather than spending yellow
on two different meanings. `progress.rs`'s `color()` match arm and its unit
test updated accordingly; still not marked stable.

## 2026-08-20 — subprocess and configuration boundary hardening

Implemented the review's Git/process hardening: configured branches are
validated for Git branch syntax and uniqueness before any subprocess or
mutation; fetch accepts only validated branch names and constructs a fully
qualified `refs/heads/<branch>` source ref; remote operands are rejected when
they begin with `-` and Git's `--` terminator is used. Pushes use
`--porcelain`, parse stable ref-status records for non-fast-forward retries,
and disable interactive prompting. Git diagnostics are bounded, credential
redacted, and control-character escaped. Updated decisions 0002, 0009, and
0013 with implementation-hardening addenda.

**Update**: Decided [0025](decisions/0025-authenticated-mapping-markers.md) —
mapping trailers remain readable but are untrusted unless accompanied by a
canonical HMAC-SHA256 state block keyed by `GITPRISM_STATE_KEY`. The key is
validated before network or mutation work and removed from every Git
subprocess environment; reserved marker-looking message lines are stripped
before gitprism generates its authenticated block.

**Update**: Decided [0026](decisions/0026-protected-versioned-policy.md) —
versioned `.gitprism.toml` and `.gitprismignore` remain reviewable, but
`setup`, `sync`, and `resolve` require the externally protected
`GITPRISM_POLICY_SHA256` digest over their exact raw bytes before parsing or
mutation. `sync` uses one verified exclude list for the entire run, and the
read-only `gitprism policy-hash` command prints the deployment pin.

**Update**: Decided [0027](decisions/0027-source-to-dest-resolution-state.md) —
source-to-dest conflicts use an authenticated Git operation ref, a filtered
synthetic patch, and a unique linked worktree. The source checkout remains
untouched; continuation validates source, policy, patch, and worktree state,
rejects excluded-path edits, and applies the allowed resolution delta back onto
the original destination tree before an ff-only push.

**Update**: Decided [0028](decisions/0028-operation-lock-and-local-advance-cas.md) —
mutating commands take a non-blocking lock in Git's common directory, and
dest-to-source local advancement is preflighted against a safe checkout and
finished with a compare-and-swap ref update. A concurrent external Git move is
never overwritten after a successful remote push.

## 2026-08-20 — operator resolution identity and Git process boundary

**Update**: Decided [0029](decisions/0029-operator-resolution-identity-and-process-boundary.md)
— conflicts remain fail-fast and operator-resolved: gitprism reproduces the
conflict, the operator edits and stages it, and explicit continuation records
the chosen result. Dest-to-source temporary cherry-pick commits now receive
the configured committer identity while preserving the picked author. Git
children scrub the state key and resolved URL fallbacks but retain normal
authentication variables such as `GIT_ASKPASS`. Git itself, its configuration,
credential helpers, and repository hooks remain a documented trust boundary;
gitprism does not claim to sandbox them. Operator command snippets use literal
`<branch>` placeholders so hostile branch names cannot become shell fragments.

## 2026-08-20 — setup rollback error reporting

Implemented the rollback safety already required by decisions 0021 and 0023:
setup now preserves its primary failure while reporting every branch, HEAD, and
control-file recovery failure; expected missing fresh branches remain harmless,
while unexpected lookup failures are surfaced. Control-file restoration
snapshots the actual source-root files, including absence, bytes, and Unix
permissions, and external `--config` input cannot replace a different
source-root config. Control-file removal failures now enter the same rollback
path. Fetch side effects remain outside rollback by design. Added deterministic
aggregation and removal-failure tests; no new architecture decision was needed.

## 2026-08-20 — byte-safe Git data

**Update**: Decided [0030](decisions/0030-byte-safe-git-data.md) — Git paths
remain raw bytes for comparisons and diagnostics where possible, malformed
bytes are escaped deterministically for terminal output, and unsupported
non-UTF-8 commit messages, tree names, and refs fail explicitly before any
commit or ref mutation. Added coverage for malformed merge-tree/index paths,
Unicode commit messages, raw remote redaction, and component-aware checkout
collision checks.

## 2026-08-20 — centralized Git process runner

**Update**: Decided [0031](decisions/0031-centralized-git-process-runner.md)
— all production Git children now use one standard-library runner with null
stdin, `GIT_TERMINAL_PROMPT=0`, concurrent bounded stdout/stderr capture, a
300-second default deadline, and a strictly bounded operator override. Timeout
or output overflow kills and reaps the direct child; incomplete output is
never parsed as if it were complete.

## 2026-08-20 — bounded repository-controlled data

**Update**: Decided [0032](decisions/0032-bounded-repository-controlled-data.md)
— control files and small Git state files are read through bounded regular-file
helpers; commit messages, branch collections, tree traversal, conflict reports,
pending history, and marker scans have static fail-closed limits. Decision 0019's
“unbounded marker scan” wording is superseded: scans still do not hide the graft
point, but stop with an error when the safety budget is exceeded.

## 2026-08-20 — authenticated resolution worktree and safe file recovery

**Update**: Decided [0033](decisions/0033-authenticated-resolution-worktree-and-safe-file-recovery.md)
— source-to-dest continuation now authenticates the exact generated worktree
locator, verifies its registration and common Git directory before opening it,
and fails closed for tampered or legacy state. Bounded reads validate the
opened handle, while setup rollback uses create-new replacement handles that
cannot follow raced symlinks or hard links. Conflict handling remains
fail-fast and operator-driven.

## 2026-08-20 — release distribution policy

**Update**: Added [playbooks/0002](playbooks/0002-release-distribution.md) to
record the approved release policy: exact `v<package-version>` tags, Linux
x86_64/macOS arm64/macOS x86_64/Windows x86_64 archives, `SHA256SUMS` for
every archive, intentionally unsigned artifacts, and no crates.io publication.

**Update**: The tagged release workflow now verifies `v<package-version>`
tags, builds/tests/smoke-checks the four approved targets, uploads the archives,
generates `SHA256SUMS`, and draft-gates GitHub publication. Artifacts remain
intentionally unsigned.

## 2026-08-20 — control files stay byte-exact through checkout

**Update**: Decided [0034](decisions/0034-control-files-stay-byte-exact-through-checkout.md)
— Windows CI surfaced that libgit2's checkout applies ordinary `core.autocrlf`/
`.gitattributes` text filtering to `.gitprism.toml`/`.gitprismignore` like any
other tracked file, silently invalidating decision 0026's pinned digest on a
machine where `core.autocrlf=true` even though nothing in the repository
changed. `policy::restore_control_files_exact` now re-writes both straight
from their blob bytes after every checkout that might place them; every other
file keeps its ordinary checkout attributes, and disabling filters for the
whole tree was rejected as overreach.

**Update**: Windows CI also exposed a `git worktree add`/`remove` failure
underneath [0033](decisions/0033-authenticated-resolution-worktree-and-safe-file-recovery.md):
`fs::canonicalize`'s Windows result is an extended-length (`\\?\`-prefixed)
path, which Git for Windows' MSYS-based git does not reliably accept as a
`worktree add`/`remove` argument. The authenticated worktree path itself
still keeps `fs::canonicalize`'s exact output everywhere — 0033's
symlink-substitution check depends on that canonical form matching itself —
`git::worktree_add`/`worktree_remove` now strip the verbatim prefix only for
the literal subprocess argument they pass to `git`.

**Update**: Code review on the PR caught two more bugs in
`policy::restore_control_files_exact` itself. Re-staging via
`Index::add_path` hashes through the working-tree filter's clean side, so a
control file whose own committed blob already contains CRLF got
re-normalized to LF before hashing — the index diverged from HEAD despite
nothing having changed; fixed by pointing the index entry straight at the
tree's own oid/mode instead of hashing anything. The raw restore write also
followed whatever already occupied the path, including a symlink or
hardlink planted there between checkout and restore — inconsistent with
0033's no-follow stance; fixed by reusing `setup`'s own remove-then-
`create_new` recovery pattern, now shared as
`policy::write_regular_file_no_follow`. See 0034's Consequences section for
detail.

**Update**: A second review round on the same PR caught two more bugs, both
about file mode rather than content, both on Unix only. (1)
`write_regular_file_no_follow` chmod'd the new file by path after closing
it — the same race its own no-follow write exists to close, since whatever
occupies the path by the time the chmod runs gets its permissions changed,
not necessarily the file just created. Fixed by applying the mode to the
still-open `File` handle before dropping it. (2)
`restore_control_files_exact`'s raw write carried over content but not
mode, so an executable control file (`100755`) silently became `100644` on
disk while the index still pointed at the executable blob — dirty under
`core.filemode=true`. Fixed by passing the tree entry's mode into the same
helper. A new Unix test commits a control file as
`FileMode::BlobExecutable`, calls the restore directly, and asserts both the
on-disk permission bits and `status_file`'s cleanliness. See 0034's
Consequences section for detail. `cargo test`: 189 passed, 0 failed.
`cargo clippy --all-targets`: clean. `cargo fmt --check`: clean.

**Update**: A third review round caught a bug in fix (2) above: applying a
git-tracked mode to the handle verbatim (the same way a *captured* mode is
restored exactly) bypasses the umask, so a restrictive umask (e.g. `077`)
that an ordinary checkout would have honored gets silently widened back to
the git mode's raw bits (`0644`/`0755`) instead of the umask-constrained
result (`0600`/`0700`) a real checkout would produce — git tracks only the
executable bit, never group/world permissions, so those bits were never
git's to dictate in the first place. Fixed by splitting
`write_regular_file_no_follow`'s single `mode: Option<u32>` into a
`RestoreMode` enum: `SubjectToUmask` passes the mode as the `open()`
creation mode (umask-constrained, what `restore_control_files_exact`
wants — mirroring a real checkout), `Exact` still applies to the open
handle after creation (umask-bypassing, what `setup`'s own recovery
wants — reproducing a previously captured mode byte-for-byte). Added
`libc` as a dev-dependency (std has no umask API) for a new Unix test that
sets `umask 077` under a mutex — following `config::ENV_VAR_LOCK`'s
precedent, since the umask is one process-global a test can't mutate
unguarded — and confirms a `100755`/`100644` control file restores to
`0700`/`0600`. See 0034's Consequences section for detail. `cargo test`:
190 passed, 0 failed. `cargo clippy --all-targets`: clean. `cargo fmt
--check`: clean.

**Update**: A fourth review round caught a real gap in that umask test
itself: its mutex only synchronizes against other tests that also take it,
and no other test in the suite has any reason to expect the process umask
to change, so none of them do — meaning every other test that creates a
file (including this file's own executable-bit test) could observe
whatever umask this test happened to have set while running concurrently,
and a panic between setting it and restoring it would have left the wrong
umask in place for the rest of the run, with no `Drop` to catch that.
Fixed by re-executing this one test alone, filtered by its own
libtest-assigned thread name (`std::thread::current().name()`), in a
freshly spawned subprocess (`std::env::current_exe()` plus `--exact
--nocapture`) — the umask change and any panic are now contained to a
process nothing else in the suite ever runs in; the parent test only
checks the subprocess's exit status, surfacing its captured stdout/stderr
on failure. The mutex is gone; no test anywhere else needed to change to
stay correct. See 0034's Consequences section for detail. `cargo test`:
190 passed, 0 failed. `cargo clippy --all-targets`: clean. `cargo fmt
--check`: clean.

## 2026-08-21 — housekeeping

**Update**: Struck the open question on `trailer_value` matching a quoted trailer
anywhere in a message. It was stale:
[decisions/0025](decisions/0025-authenticated-mapping-markers.md) already replaced
that loose scan with a single canonical final state block that resume and
loop-prevention only trust once its HMAC verifies, closing the exposure described.
No code changed.

**Update**: An external security review found the README's "Mapping state key"
section overstated a secrecy guarantee: it said `GITPRISM_SOURCE_URL` /
`GITPRISM_DEST_URL` fallback values are "scrubbed" from Git subprocesses
alongside `GITPRISM_STATE_KEY`, implying the resolved URL is unavailable to
them. It isn't — `fetch`, `remote_ref_exists`, and `push` in `src/git.rs` all
pass the resolved URL to Git as a command-line argument, visible to any
same-user process (`ps`, `/proc/<pid>/cmdline`) and capturable in CI logs or
crash reports, regardless of the environment scrubbing. Corrected the README
to state that plainly, kept the true claim (the gitprism-specific env vars
aren't inherited, so a hook can't read them out of the environment), and added
guidance against embedding credentials in repository URLs at all. Also dropped
the credential-bearing rationale from the `[source].url` / `[dest].url` bullet,
which recommended the env-var fallback for exactly the URLs this now warns
against; the per-environment rationale stays.
[decisions/0013](decisions/0013-repo-urls-optional-fall-back-to-env-vars.md)
states the same credential-bearing rationale in its Context section and was
left unchanged — flagged for separate handling. No code changed.

**Update**: Added a 2026-08-21 addendum to
[decisions/0013](decisions/0013-repo-urls-optional-fall-back-to-env-vars.md)
withdrawing its credential-secrecy rationale, the item flagged above:
`fetch`/`remote_ref_exists`/`push` in `src/git.rs` pass the resolved URL to
Git as a command-line argument, so env-scrubbing does not make it secret. The
decision itself — `[source].url`/`[dest].url` optional with env-var fallback —
is unchanged; only the withdrawn rationale is superseded. Updated 0013's
`design/decisions/index.md` entry to match. No code changed.

## 2026-08-21 — pending history is first-parent

**Update**: Added [decisions/0035](decisions/0035-pending-history-is-first-parent.md).
An external review found, and this decision confirms by reproduction, that
`pending_commits` walks the full DAG while `build_pending_dest_tip` and
`build_pending_source_tip` derive their three-way-merge base from
`parent(0)` — so a merge's own side-branch commits get replayed against a
base tree the dest/source chain was never at, and a conflict a human already
resolved inside the merge commit gets hard-stopped again on the side
branch's own diff. `pending_commits` gains `Revwalk::simplify_first_parent()`,
the same idiom decisions/0019 applied to the marker scans, closing the gap
0019's own Consequences explicitly left open ("no change to
`pending_commits` ... or `build_pending_dest_tip`/`build_pending_source_tip`'s
own walks"). Also corrects this file's earlier claim, in the entry
documenting decisions/0016, that the interleaved-branch churn had
"disappear[ed]" — it hadn't; the test comment in
`run_does_not_duplicate_a_no_ff_merges_content_on_dest`
(now `src/commands/sync/tests/source_to_dest.rs`, ~lines 3281-3288 at the time) still records it as an open
design question, and this decision is what actually removes it. No code
changed in this commit; the implementation and its test coverage are a
follow-up.

**Update**: Implemented. `pending_commits` (now `src/commands/sync/mod.rs`) gained
`revwalk.simplify_first_parent()` between `hide()` and `set_sorting()` — the
one-line change decisions/0035 specified, following the same
`.context(...)` idiom as the two `simplify_first_parent()` calls decisions/0019
already added. No other production code changed.

Added the test coverage decisions/0035's Consequences enumerated:
`run_honors_a_conflict_resolved_by_hand_inside_a_merge_commit` (the
regression — confirmed failing before the fix with a genuine `shared.txt`
merge-tree conflict hard-stop, exactly as 0035 predicted, then passing
after); `run_applies_a_clean_two_parent_merge_without_replaying_the_side_branchs_own_commit`
(asserts dest's own commit count, since the two pre-existing merge tests
assert only final content and can't tell the two walks apart);
`pending_commits_still_hides_a_boundary_reachable_only_via_a_merges_second_parent`
(a direct unit test on `pending_commits` confirming `hide()`'s own ancestor
exclusion still reaches a boundary's non-first parent);
`run_applies_a_squash_merged_source_commit_as_a_single_dest_commit` and
`run_applies_a_rebased_linear_source_history_commit_by_commit` (regression
cases, named and commented as such — both single-parent, unaffected);
`run_carries_a_real_two_parent_merge_on_dest_into_source_as_one_net_change`
(dest→source's first real-merge coverage, since `pending_commits` is
shared); and `run_correctly_merges_a_new_source_merge_onto_a_dest_tip_shaped_by_the_old_full_dag_walk`
(the migration case — dest hand-built to match the old full-DAG walk's
three-commit output, then a new merge processed under the new walk against
it). All seven passed without needing to weaken or alter any pre-existing
test.

Also corrected the test comment this entry's own claim was about: it
actually lives in `run_carries_a_merge_of_two_diverged_source_branches_to_dest_exactly_once`
(not `run_does_not_duplicate_a_no_ff_merges_content_on_dest`, as both this
entry and decisions/0035 itself misattributed it) — rewritten to record that
decisions/0035 removed the interleaved-branch churn, instead of describing
it as an open design question.

`cargo test`: 197 passed, 0 failed (up from 190). `cargo clippy --all-targets
-- -D warnings`: clean. `cargo fmt --check`: clean.

## 2026-08-21 — branch-additive exclusions

**Update**: Added [decisions/0036](decisions/0036-branch-additive-exclusions.md).
An external security review found a real disclosure path: decisions/0026
loads one verified `ExcludeList` from the working tree per `sync` run and
never loads a branch-tip version, confirmed in `src/commands/sync/mod.rs::run`
(~lines 101-103 at the time). A feature branch that adds sensitive content and
correctly adds its own `.gitprismignore` entry excluding it has that
instruction discarded — the content is mirrored to dest anyway — and per
this file's own still-open "a file that already reached dest and is later
added to `.gitprismignore` stays on dest forever" item, that disclosure is
irreversible.

Decided: effective source→dest exclusion becomes `trusted.is_excluded(path)
|| branch.is_excluded(path)`, two independent `ExcludeList` matchers rather
than one concatenated file — concatenation would let a branch's own `!`
negation un-exclude trusted content, while independent matchers keep the
branch list monotone (add-only). `branch` is the union of every
`.gitprismignore` found across the commits being replayed for that branch
this run, not the branch tip alone, so an exclusion added in an earlier
commit can't be undone by a later one deleting the line — replayed content
already reached dest by then. `branch` is deliberately outside
`GITPRISM_POLICY_SHA256`: the digest is one static value with no per-branch
dimension, and extending it to branch tips would just reproduce today's bug
rather than fix it.

Also records the amendment's own limits: a branch whose entire remaining
content becomes covered by its own new exclusions filters to a no-op against
a landing branch, so decisions/0018's `already_merged_into_a_landing_branch`
classifies it as already-merged-and-cleaned-up and it is never created on
dest — the leak moves rather than disappears, and 0018 already accepted this
shape of tradeoff for a different cause. A branch that never adds an
exclusion for sensitive content it introduces is still exported unchanged;
gitprism cannot infer sensitivity. Checked `design/references/` for
per-branch or additive-filtering precedent: none found among josh, Copybara,
git-subtree, git-filter-repo, or jujutsu.

No code changed in this commit. Implementation (an `ExcludeList` holding
more than one matcher, reading `.gitprismignore` per replayed commit, and
the enumerated test list) is a follow-up.

## 2026-08-21 — branch policy mismatch fails closed

**Update**: Added [decisions/0037](decisions/0037-branch-policy-mismatch-fails-closed.md),
superseding [decisions/0036](decisions/0036-branch-additive-exclusions.md).
`AGENTS.md` (commit `e213f72`) added a working-style rule preferring operator
intervention over novel automation, defaulting to "stop and involve the
operator" when Git has no safe primitive for the recovery and resolution
would require guessing intent. 0036's own Prior art section already found no
precedent for its proposed per-branch additive-exclusion union among josh,
Copybara, git-subtree, git-filter-repo, or jujutsu, which makes it exactly
the novel automation the new rule defaults against. The project owner chose
fail-closed over the union.

Decided: a source→dest branch replaying a commit whose `.gitprismignore` or
`.gitprism.toml` is present and byte-differs from the digest-pinned,
already-verified working-tree policy (decisions/0026) halts that branch —
`Outcome::Error`, naming the branch, commit, offending file, and remedy
(update `GITPRISM_POLICY_SHA256` or reconcile the branch) — while other
branches keep syncing and the overall `sync` exit status is non-zero. Absence
of a control file is not a mismatch, since the trusted policy already applies
regardless of a commit's own content; only present-and-different is
ambiguous. No second policy source is introduced: decisions/0026's one
verified `ExcludeList` for every branch stands unchanged, and
`already_merged_into_a_landing_branch` (now `src/commands/sync/mod.rs`, ~line 1042) is
confirmed untouched, so 0036's leak-moves-to-silent-non-mirroring side effect
does not recur — a mismatching branch now halts loudly instead of vanishing.
Also notes the sanctioned `GITPRISM_POLICY_SHA256`-change workflow (a
control-file-only branch) now halts with an explicit message rather than
risking silent already-merged classification, an improvement, and states
plainly that every legitimate branch-level control-file change now needs
operator action first — the cost the new rule accepts.

No code changed in this commit. Implementation (threading
`VerifiedPolicy.config_raw`/`ignore_raw` into `sync_pair_to_dest_with_key`,
the per-commit comparison, and the enumerated test list) is a follow-up.

**Update**: Implemented decisions/0037. `run()` now binds
`verified_policy.ignore_raw`/`config_raw` (previously unconsumed) alongside
`config`/`exclude_list`, and threads both into `sync_pair_to_dest_with_key`.
The check is a pre-pass: for each branch, after `dest_tip`/`boundary` are
resolved (either from a real dest fetch or, for a not-yet-mirrored branch,
`newest_dest_marker_opt_for_branch`) but *before* `decisions/0018`'s
"already merged into a landing branch" classification and before
`build_pending_dest_tip` builds or pushes anything, `pending_commits(boundary,
source_tip)` is walked (skipping the same `Setup`/`DestToSource`
loop-prevented commits `build_pending_dest_tip` itself never replays) and
each commit's root-tree `.gitprismignore`/`.gitprism.toml` entry is read
(bounded by `limits::MAX_CONTROL_FILE_BYTES`, `src/commands/sync.rs`'s new
`read_control_file_blob`) and compared byte-for-byte against the pinned raw
bytes. Absence is skipped (not a mismatch); a present-and-different file
returns a `PolicyMismatch { commit, filename }` and the branch reports
`Outcome::Error` (via `policy_mismatch_message`, naming the branch, commit,
and offending filename, and telling the operator to re-run
`gitprism policy-hash` or reconcile the branch) with **nothing pushed** —
`sync_pair_to_dest_with_key` returns `Ok(true)` instead of erroring, so
`run()`'s branch loop moves on to the next branch rather than aborting
(decisions/0024's precedent). Moving the mismatch check ahead of the
"already merged" classification is what makes the sanctioned
`GITPRISM_POLICY_SHA256`-change workflow (a branch whose only diff is an
unapproved control file) halt loudly instead of being silently read as
already-merged-and-cleaned-up. `run()` accumulates an
`any_branch_halted_for_policy_mismatch` flag across the branch loop, calls
`reporter.finish()` once every branch is processed (same as the clean-exit
path), and only then `anyhow::bail!`s if any branch halted — so the pinned
bar always ends cleanly and the run's exit status is non-zero without
cutting any other branch's sync short.

Chose not to add a new `Outcome` variant: reused `Outcome::Error` (already
distinct from `Outcome::Warning` since decisions/0024) plus the mandatory
non-zero `run()` exit, which decisions/0037 itself accepts as sufficient —
a mismatch already can't be mistaken for `Outcome::Warning`'s benign,
run-still-succeeds shape, and a new variant would only duplicate
`Outcome::Error`'s existing color/label without changing behavior.

Six tests added to `src/commands/sync.rs`: a differing `.gitprismignore`
halts the branch with nothing pushed; same for `.gitprism.toml`; a commit
with no control file at all replays normally; a commit whose control file
matches the pin byte-for-byte syncs normally; one branch halting still lets
another branch sync while `run()` itself returns an error (asserting both
halves); and a control-file-only branch (the sanctioned policy-change
workflow) halts with the mismatch message rather than being classified
already-merged-and-cleaned-up. Pre-implementation, tests 1/2/3/4/6 (written
against the wrapper's new `Result<bool>` signature) failed to compile against
the old `Result<()>` signature (`cannot apply unary operator '!' to type
'()'`); isolating test 5 alone against the unmodified code showed the real
behavioral gap directly: `run()` returned `Ok(())` and printed `main: skipped
(source -> dest) — up to date, nothing to sync` — the differing
`.gitprismignore` was silently absorbed since it filters to no visible tree
change, exactly the disclosure risk decisions/0037 closes.

Verification: `cargo test` — 203 passed (197 baseline + 6 new), 0 failed;
`cargo clippy --all-targets -- -D warnings` — clean; `cargo fmt --check` —
clean.

## 2026-08-21 — branch authority determines history rewriting

**Update**: Added [decisions/0038](decisions/0038-branch-authority-determines-whether-history-may-be-rewritten.md),
formalizing `requirements/0001` step 3 as amended separately in `cdac783`:
force semantics depend on which branch authority owns the history, not on
push direction. Round-tripped branches (`config.branches`) stay
fast-forward-only both ways, with persistent divergence handed to the
operator without a prescribed reconciliation method. Mirror-only branches
may be force-updated on source→dest to mirror a deliberately rewritten
source branch, but only after decisions/0009's bounded refetch-and-recompute
is exhausted — decisions/0009 itself is unchanged, this only defines what
happens after its retries run out. Force is made opt-in and visible via an
explicit two-variant `PushMode` every push call site must declare, rather
than a separate force helper. Classified the four existing `git::push` call
sites by branch authority: `src/commands/sync/mod.rs:736` (source→dest, role
depends on current `config.branches` membership), `src/commands/sync/mod.rs:1418`
(dest→source, always round-tripped), `src/commands/resolve.rs:335` and
`:579` (dest pushes in source→dest resolve — must be classified by
`config.branches` membership too, since `Direction::SourceToDest` accepts
any local branch, not just round-tripped ones), and `src/commands/resolve.rs:1324`
(source push in dest→source resolve, always round-tripped). Recorded a
standing operator hazard: branch authority is decided by current
`config.branches` membership, so editing that list silently changes which
branches gitprism may rewrite. Rejected `--force-with-lease` for any branch
type, verified directly against real git: a lease with a correct expected
value still force-pushed a divergent history and the remote reported
`(forced update)`; separately, plain push already rejects every race that
could lose a concurrent writer's work, and the one race a lease adds
detection for (remote moved to a commit gitprism already had) is harmless.
Reconciled with `requirements/0001`'s unchanged git-filter-repo objection:
that objection is to force-push as the permanent steady-state sync
mechanism, which this decision does not create — the steady state stays
fast-forward, and force fires only as an exceptional response to a
deliberate source-side rewrite. Prior art: GitLab push mirroring (already
cited in decisions/0018 as the closest analogue) force-updates a diverged
mirror by default, confirmed directly from GitLab's docs; no other
already-reviewed tool (josh, Copybara, git-subtree, jujutsu, git-filter-repo)
was found to force-update a mirror to match an authoritative upstream. No
code changed in this commit; `requirements/0001` was amended separately in
`cdac783`.

## 2026-08-21 — mirror-only source rewrites rebuild the projection

**Update**: Added [decisions/0039](decisions/0039-mirror-only-source-rewrites-rebuild-the-projection.md),
extending decisions/0038. Starting 0038's implementation surfaced that its
force path is unreachable as written: `dest_resume_point_for_branch`
(`src/commands/sync.rs`) refuses a rewritten mirror-only branch — rebase,
amend, or reset — before any push is attempted, because
`dest_tip_is_accounted_for`'s Case 1 still recognizes the old, pre-rewrite
dest tip via gitprism's own stale marker, `newest_source_marker` returns the
pre-rewrite source tip as the boundary, and `source_tip` no longer descends
from it. This investigation is what stopped 0038's implementation and
produced this decision instead of a workaround.

Decided: a rewritten mirror-only branch is a positively identified state —
mirror-only (absent from `config.branches`), a dest ref exists, a prior
gitprism marker is found, and source no longer descends from the previous
boundary — checked directly, not reached by exhausting decisions/0009's
retries. Explicitly rejected framing this as "force after failed retries":
that reads as a general escalation policy a future contributor could extend
to a round-tripped branch's persistent divergence, which is exactly the
operator boundary 0038 draws and `AGENTS.md`'s operator-intervention rule
protects. Decisions/0009's refetch-and-recompute keeps its existing,
narrower meaning — handling a genuine concurrent race — unchanged in both
push modes. On a detected rewrite, the projection rebuilds from the same
`(boundary, dest_tip)` `newest_dest_marker_opt_for_branch` already reads off
source's own graft-derived first-parent history for the `!dest_ref_exists`
case (decisions/0006) — no second rebuild mechanism — then force-pushes via
0038's `ForceMirrorOnly`. Named the authority invariant explicitly:
independent dest advancement on a mirror-only branch may be discarded only
because the branch is currently absent from `config.branches`
(decisions/0017 guarantees dest→source never touches such a branch, so
nothing on its dest ref is dest's own independent contribution). Narrows
0038's `resolve.rs` guidance: `resolve` never runs this fresh resume-point
detection, so every `resolve.rs` push stays fast-forward-only regardless of
branch authority, refining rather than contradicting 0038's own table.
Restates, without re-deriving, 0038's config-role hazard (branch authority
is decided by current `config.branches` membership, re-evaluated every run).

Checked `design/references/` for prior art on rebuilding a projection from a
shared base after a detected rewrite, as distinct from simply force-updating
a ref: found nothing — GitLab's push-mirror docs (already cited in
decisions/0018/0038) describe the force-update outcome but not a rebuild
step, since a plain mirror push has no filtering stage to rebuild in the
first place.

No code changed in this commit — decisions/0038's `PushMode` enum and this
decision's rewrite-detection/rebuild path are still to be implemented
together.

**Update**: Implemented decisions/0038's `PushMode` together with 0039's
rewrite detection and rebuild.

`git::push` (`src/git.rs`) now takes a required `PushMode` (`FastForwardOnly`
| `ForceMirrorOnly`) at every call site; the refspec construction itself is
pulled into a small `push_refspec` helper so the two modes' exact wire shape
(plain vs. `+`-prefixed) is unit-tested directly. Per-call-site
classification: `sync.rs`'s source→dest push (`sync_pair_to_dest_with_key`)
is the only site that can select `ForceMirrorOnly`, and only after
establishing both that `branch` is absent from `config.branches` and that
`mirror_only_rewrite_detected` positively identified a rewrite; `sync.rs`'s
dest→source push, the round-tripped `resolve.rs` source-to-dest paths
(`start_source_to_dest`, `finish_source_to_dest`), and `resolve.rs`'s
dest-to-source `finish` all stay `FastForwardOnly` unconditionally, matching
0039's narrowing of 0038's `resolve.rs` guidance. The two test-only call
sites (`resolve.rs`'s and `sync.rs`'s `bare_source_remote_seeded_at`
fixtures) were mechanically updated to `FastForwardOnly`.

Rewrite detection is `mirror_only_rewrite_detected` (`src/commands/sync.rs`),
called only from the arm where `dest_resume_point_for_branch` has already
returned `Ok(None)` for a branch absent from `config.branches` — the four
conditions are checked directly there, not by counting retries:
`dest_tip_accounted_for` (a new three-way split of the old boolean
`dest_tip_is_accounted_for`, distinguishing "a prior gitprism sync landed
here" from "dest is still sitting at the graft") must say
`ViaPriorGitprismSync`; `newest_source_marker` must find a boundary; that
boundary must exist in this clone's odb; and `source_tip` must fail
`graph_descendant_of` against it. Decisions/0009's retry loop is untouched —
it still only fires on an actual push rejection, and a rewrite is
re-detected fresh on every loop iteration rather than assumed from a retry
count. On a detected rewrite, the rebuild target comes from the existing
`newest_dest_marker_opt_for_branch(repo, source_tip, ...)` call the
`!dest_ref_exists` arm already uses — no second base-finding path.

The exhausted-retries message (`sync/mod.rs:519`, `sync/mod.rs:1404` before this
change) is now built by one pure function,
`divergence_after_exhausted_retries_message(branch, ff_target)`: names the
branch, says the two sides diverged, and defers to the operator via
"ordinary git" — verified by a direct unit test to never contain "merge",
"rebase", or "cherry-pick".

Tests added (`src/git.rs`, `src/commands/sync.rs`): `push_refspec`'s two
wire-shape unit tests; `push_force_mirror_only_overwrites_a_diverged_dest_branch_outright`
(an outright force, no lease semantics — no expected-old-value is ever
passed to `push`); three rewrite fixtures —
`sync_pair_to_dest_rebuilds_a_mirror_only_branch_rewritten_by_a_rebase`,
`..._by_an_amend`, and
`..._reset_to_an_earlier_commit_plus_a_new_commit` — each confirming the old
mirror history is replaced and dest ends at the rewritten content;
`sync_pair_to_dest_incorporates_a_benign_race_on_a_mirror_only_branch_via_recompute_not_force`,
which pre-pushes a gitprism-shaped dest commit naming exactly the source tip
already being synced (`boundary == source_tip`, so rewrite detection is
never even reached) and confirms the next sync extends it by ordinary
fast-forward rather than replacing it; the authority-invariant pair
`sync_pair_to_dest_discards_a_mirror_only_branchs_content_naming_an_unrelated_source_commit`
and `..._stops_..._instead`, built from one shared fixture that gives dest a
*validly marked* gitprism commit naming a sibling source commit this clone
never had — identical dest-side state, differing only in `feature-x`'s
`config.branches` membership, proving that membership alone licenses the
discard; and the message unit test above. Pre-implementation, the rebase
test failed with the old refusal ("isn't at a point this clone can safely
build on..."), reproduced by temporarily disabling the new detection arm;
the benign-race test failed to compile at all against the pre-task `git::push`
signature (13 errors, including its own call site), since it directly
exercises the new `PushMode` API.

Verification: `cargo test` — 213 passed, 0 failed (baseline 203 plus 10 new:
3 in `git.rs`, 7 in `sync.rs`). `cargo clippy --all-targets -- -D warnings` —
clean. `cargo fmt --check` — clean after `cargo fmt`.

## 2026-08-21 — mirror-only skip message states what was observed

**Update**: `sync_pair_to_dest_with_key`'s decisions/0018 Case 2 skip note
read "already merged into {landing:?}, cleaned up there" — asserting a
deletion that may never have happened, since the same note fires for a
branch that never had a dest ref at all (its filtered content simply
coincides with the landing branch's). Replaced with a new pure function,
`mirror_only_skip_note(landing)` (`src/commands/sync.rs`), returning "its
filtered content is already fully present in {landing:?}" — true in both
cases the classification covers, with no claim of deletion, cleanup, or
prior existence on dest. Unit-tested directly
(`mirror_only_skip_note_names_the_landing_branch_and_asserts_no_deletion_or_prior_existence`),
following the precedent already set by `policy_mismatch_message` and
`divergence_after_exhausted_retries_message`: extract the note, test the
pure function, since the reporter has no capturing sink. No existing test
asserted the old wording as a behavioral expectation, so none needed
updating. `decisions/0037`'s note that this correction was "a separate,
still-open item" is updated to record it as resolved; `decisions/0018`
itself never quoted the old string verbatim, so it needed no change.
`decisions/0020`'s two verbatim quotes of the pre-indicatif `eprintln!`
output (its own historical "today's call sites" example, dated before this
fix) were left as-is — they document what the code said at the time that
decision was written, not a claim about current wording.

Verification: `cargo test` — 214 passed, 0 failed (baseline 213 plus 1 new).
`cargo clippy --all-targets -- -D warnings` — clean. `cargo fmt --check` —
clean.

## 2026-08-21 — unreadable control-file entry stays a per-branch mismatch

**Update**: Fixed `read_control_file_blob` (`src/commands/sync.rs`) aborting the whole `run` — instead of just that branch (decisions/0037) — when a pending commit's `.gitprismignore`/`.gitprism.toml` was a directory/gitlink (`find_blob` failing) or over `MAX_CONTROL_FILE_BYTES` (`anyhow::bail!`); both now classify as that branch's `PolicyMismatch` via a new `PolicyMismatchReason`, and `policy_mismatch_message` states the actual reason. Addendum recorded in `decisions/0037`.

Verification: `cargo test` — 217 passed, 0 failed (baseline 214 plus 3 new).
`cargo clippy --all-targets -- -D warnings` — clean. `cargo fmt --check` —
clean.

## 2026-08-21 — 0038 amended to flag its own overturned retry-escalation framing

**Update**: [decisions/0038](decisions/0038-branch-authority-determines-whether-history-may-be-rewritten.md)
still framed mirror-only force as "escalate after decisions/0009's retries
are exhausted" throughout its front-matter description and body, despite
[decisions/0039](decisions/0039-mirror-only-source-rewrites-rebuild-the-projection.md)
explicitly overturning that framing as load-bearing (0039: "force is not an
escalation after failed retries"). Left as-is, a `status: stable` record
reads as current guidance and could lead a future reader to implement the
rejected escalation shape without ever reaching 0039. Corrected the
front-matter description, added a supersession note before `# Context`
naming what 0039 overturned (the retry-escalation trigger) and what still
stands (the branch-authority rule itself), and annotated every stale
in-body passage inline with a bracketed pointer to 0039 rather than
deleting or rewriting the original reasoning. `--force-with-lease` passages
were left completely untouched — that question is under separate active
review. No code changed.

## 2026-08-21 — mirror-only force becomes a compare-and-swap lease

**Update**: Decided [decisions/0040](decisions/0040-mirror-only-force-is-a-compare-and-swap-lease.md)
— an external review found `PushMode::ForceMirrorOnly`'s unconditional
`+<oid>:refs/heads/<branch>` refspec silently overwrites a concurrent dest
advance between fetch and push, making decisions/0009's refetch-and-recompute
retry loop unreachable for that race. Fixed by pushing with an explicit
`--force-with-lease=refs/heads/<branch>:<fetched-dest-oid>` instead, verified
against real git: a stale lease is rejected with the same `!`/`[rejected]`
porcelain shape `is_non_fast_forward_rejection` already matches, so the
existing retry loop already routes it into decisions/0009's mechanism with no
new plumbing. `PushMode::ForceMirrorOnly` gains a required `expected_dest:
Oid` field. Revises decisions/0038's blanket "no lease mechanism anywhere"
conclusion for mirror-only force only — a lease still must never enable
force on a round-tripped branch — annotated in place the same way `119c16b`
annotated 0038's retry-escalation passages. No code changed.

## 2026-08-21 — mirror-only force implemented as a compare-and-swap lease

**Update**: Implemented [decisions/0040](decisions/0040-mirror-only-force-is-a-compare-and-swap-lease.md).
`PushMode::ForceMirrorOnly` now carries a required `expected_dest: Oid` and
`git::push` sends it as `--force-with-lease=refs/heads/<branch>:<expected_dest>`
with a plain, non-`+`-prefixed refspec, instead of the old unconditional `+`
force. `expected_dest` is the dest tip `sync_pair_to_dest_with_key` actually
fetched, captured before the `match` that later rebinds `dest_tip` to the
graft-derived rebuild base — using the post-match value would have made
every lease compare against the wrong OID and force would never fire.
Verified against real git that a stale lease is rejected with the same `!`
/ `[rejected]` porcelain shape a plain non-fast-forward rejection uses, so
it already routes into decisions/0009's retry loop with no new plumbing —
also caught, only by testing against a real local remote, that the lease
flag must precede the `--` operand separator or git parses it as a literal
positional refspec instead of an option. `PushOutcome::RejectedNotFastForward`
and `is_non_fast_forward_rejection` are renamed to `RejectedRefMoved` and
`is_ref_moved_rejection`, since a stale lease is not literally a
non-fast-forward rejection and the old names would read as proof the retry
arm is dead code for a forced push.

Verification: `cargo test` — 218 passed, 0 failed (baseline 217 plus 1 net
new: one unit-like `ForceMirrorOnly` test replaced by two lease tests, two
`push_refspec` tests replaced by two `push_args` tests). `cargo clippy
--all-targets -- -D warnings` — clean. `cargo fmt --check` — clean.

## 2026-08-21 — a rewrite that rebuilds to the base is still pushed

**Update**: Fixed `sync_pair_to_dest_with_key` computing `new_dest_tip` as
`build.new_tip.or((!dest_ref_exists).then_some(dest_tip))` unconditionally,
including in decisions/0039's detected-rewrite arm, where `dest_ref_exists`
is always `true` — the expression there reduced to `build.new_tip.or(None)`,
so whenever `build_pending_dest_tip` constructed no commit (a `git reset
--hard` back to a commit that already carries a `Gitprism-Dest-Commit`
trailer, or a rewrite whose replacement commits all filter to no change
against the rebuild base — the commonest rewrite shape, not an edge case),
nothing was pushed at all and dest silently kept the discarded pre-rewrite
history while the run reported success. The fallback to `dest_tip` (in this
arm, the graft-derived `rebuild_dest_tip`) now also applies whenever the
push mode is `ForceMirrorOnly`, regardless of whether a commit was built;
`FastForwardOnly`'s own fallback, which only ever covers a genuinely
brand-new branch, is untouched. The reporter's completion note for this
specific case now says dest was rebuilt from the shared graft with no new
commits needed, rather than reusing generic done/skip wording that could
read as commits having been pushed. Addendum recorded in decisions/0039.

Verification: `cargo test` — 221 passed, 0 failed (baseline 218 plus 3 new).
`cargo clippy --all-targets -- -D warnings` — clean. `cargo fmt --check` —
clean.

## 2026-08-25

**Update**: Decided [decisions/0041](decisions/0041-dest-to-source-fetches-its-own-configured-branch-when-absent-locally.md),
surfaced by a real GitLab deployment: a pipeline triggered by a push to `feature-x`
leaves that job's checkout with no local branch for `develop`, even though `develop`
is in `config.branches` — GitLab CI's default git strategy only fetches the single
ref that triggered the pipeline. `sync_pair_from_dest_with_key`'s first attempt
silently assumed every `config.branches` entry was already a local branch; it now
fetches a missing one from source's own remote and creates the local branch itself,
reusing the exact fetch the push-race retry path already had. Not a trigger problem
— playbooks/0001's push/manual/schedule triggers are unchanged.

**Update**: Implemented decisions/0041. TDD: added
`sync_pair_from_dest_fetches_the_local_branch_when_absent_from_the_checkout`
(deletes the local `develop` branch after grafting, seeds an independent dest
commit, and expects a clean sync instead of a NotFound failure), confirmed it failed
against the old code, then changed `sync_pair_from_dest_with_key`'s `attempt == 0`
arm to fetch and create the local branch on `find_branch`'s `NotFound` instead of
propagating it.

Verification: `cargo test` — 222 passed, 0 failed (baseline 221 plus 1 new).
`cargo clippy --all-targets -- -D warnings` — clean. `cargo fmt --check` — clean.

## 2026-08-26 — .gitprism.toml drops out of the per-commit policy check

**Update**: A real deployment hit decisions/0037's per-commit control-file check on
`.gitprism.toml`: the operator updated the config and re-pinned
`GITPRISM_POLICY_SHA256`, then `sync` still halted on an earlier, still-pending
commit on the same branch carrying a previous config version — the setup-iteration
shape, several config edits made before the first successful sync ever ran. Decided
[decisions/0042](decisions/0042-gitprism-toml-drops-out-of-the-per-commit-policy-check.md):
0037's per-commit comparison now applies to `.gitprismignore` only.
`.gitprism.toml` never had 0036's disclosure vector — it's self-excluded from dest
and doesn't gate what content gets filtered per commit — so it keeps only
decisions/0026's single global verification, unchanged.

**Update**: Implemented decisions/0042. TDD: replaced
`sync_pair_to_dest_halts_a_branch_whose_replayed_commit_has_a_differing_gitprism_toml`
with `sync_pair_to_dest_replays_a_commit_with_a_differing_gitprism_toml_normally`
(two pending commits with differing `.gitprism.toml` content, neither yet synced to
dest), confirmed it failed against the old code, then removed `.gitprism.toml` from
`find_control_file_policy_mismatch`'s per-commit loop and dropped the now-unused
`config_raw` parameter from it, `sync_pair_to_dest_with_key`, and the test-only
`sync_pair_to_dest` wrapper. `VerifiedPolicy.config_raw` in `policy.rs` is untouched
— decisions/0026's digest still needs it.

Verification: `cargo test` — 222 passed, 0 failed (same count: one test replaced,
not added). `cargo clippy --all-targets` — clean.

## 2026-08-26

**Update**: Addendum to [decisions/0039](decisions/0039-mirror-only-source-rewrites-rebuild-the-projection.md):
a real deployment hit condition 4's missing-boundary-object branch on an
ordinary `git commit --amend && git push --force` of a mirror-only branch —
a case this decision already lists as in scope — because a fresh CI clone
never has the pre-rewrite tip the boundary trailer names, and a missing
object was (correctly, at the time) treated as "can't tell, refuse" rather
than a confirmed rewrite. `Repository::is_shallow` resolves the ambiguity
deterministically: on a non-shallow clone, nothing else can explain a
missing boundary object, so it's now read as confirmed. On a shallow clone
the ambiguity is real and the existing refusal stands. Found alongside it: the
existing amend/rebase/reset tests never actually exercise this path, since
they rewrite `source_repo` in place and the pre-rewrite object never leaves
the object database — closing that gap is tracked as part of the same
implementation.

**Update**: Implemented the addendum. TDD: added
`sync_pair_to_dest_rebuilds_a_mirror_only_branch_when_the_boundary_object_is_missing_from_a_non_shallow_clone`,
which runs the amend rewrite against a genuinely separate `fresh_clone_of_branch`
fixture (a real `git fetch` into a brand-new repo, so the pre-rewrite tip is
truly absent, not just orphaned-but-present the way the in-place `branch(...,
force: true)` rewrite tests leave it) — confirmed it failed with today's
"isn't at a point this clone can safely build on" refusal against the old
code. Added the shallow counterpart
(`sync_pair_to_dest_still_refuses_a_mirror_only_branch_when_the_boundary_object_is_missing_from_a_shallow_clone`,
a `--depth=1` fetch) as a regression guard, confirmed it already passed
(refusal is correct there and unchanged). Fixed `mirror_only_rewrite_detected`
in `sync.rs`: split the `boundary == source_tip || find_commit(boundary).is_err()`
guard so a missing boundary object now returns `!repo.is_shallow()` instead of
an unconditional `false` — `dest_resume_point_for_branch`'s own, separate
missing-object check (shared with round-tripped branches) is untouched.

Verification: `cargo test` — 224 passed, 0 failed (222 + 2 new). `cargo clippy
--all-targets` — clean.

## 2026-08-26 — narrow the missing-object check to NotFound, document two limitations

**Update**: A code review of `fb6763d` found `mirror_only_rewrite_detected`'s
`repo.find_commit(boundary).is_err()` treats any libgit2 error as "object
missing," which on a non-shallow clone now resolves to a confirmed rewrite
and a force-push — a transient ODB error or corruption would be misread as a
rewrite instead of failing loudly, against AGENTS.md's own "fail clearly and
let the operator resolve it" default. Narrowed to `Err(error) if error.code()
== git2::ErrorCode::NotFound`, the same guard already used at `sync/anchor.rs:1618` at the time
for an unrelated missing-object case; every other `Err` now propagates with
context. Investigated empirically what `find_commit` actually returns for a
present-but-wrong-type object (a tree/blob oid): also `ErrorCode::NotFound`
(different `ErrorClass`, same code) — libgit2 doesn't distinguish "wrong
type" from "absent" here, so that case stays on the missing-object path
either way. A genuinely different code is realistic: a loose object file this
process can't read reports `ErrorCode::Locked`, confirmed with a chmod'd
object in a new test
(`mirror_only_rewrite_detected_propagates_a_real_lookup_failure_instead_of_guessing`),
which fails as `Ok(true)` against the pre-narrowing code. Updated
`mirror_only_rewrite_detected`'s own doc comment, which still described the
missing-object case as never counting as a detected rewrite — no longer true
on a non-shallow clone — and trimmed the inline comment `fb6763d` added,
which restated decisions/0039's addendum prose inline, to a short pointer at
the addendum instead (AGENTS.md: no code comments duplicating existing
documentation).

Also recorded, per decisions/0039's addendum, as known accepted limitations
rather than fixed: `Repository::is_shallow` is a whole-repository flag, not
scoped to the branch under evaluation, so a shared `Repository` handle with
any ref ever shallow-fetched reads `true` for every branch's check that
`sync` run — a fully-fetched branch with a genuine rewrite falls back to
refusal instead of rebuilding (fails safe, confirmed git/libgit2 expose no
finer granularity: `.git/shallow` is a flat, non-branch-scoped list). And a
non-shallow read doesn't strictly prove the odb holds everything reachable
from `source_tip` for a clone made with `--reference`/`--shared`/alternates,
never marked shallow but able to lose objects if the alternate store is
independently pruned — gitprism doesn't create such clones itself but
doesn't preclude one.

Also fixed `fresh_clone_of_branch`'s shallow-clone test fixture: it hand-rolled
a `std::process::Command` git invocation for `--depth=1`, bypassing
`git::fetch`'s validation and diagnostics. `git.rs`'s `fetch` is now split
into a shared `fetch_with_depth(..., depth: Option<u32>)` and a thin public
`fetch` (`depth: None`); a `#[cfg(test)]`-only `fetch_shallow` exposes
`Some(depth)` for the fixture, reusing the same validation and diagnostics —
gitprism itself never calls it, only tests do.

Also factored the amend rewrite test and the two new fresh-clone tests'
~30-line-each duplicated setup (dest with one commit, source grafted onto
it, a mirror-only `feature-x` branch synced once) into
`mirror_only_feature_branch_synced_once`, the same precedent
`repository_with_commits` already set in this file.

Verification: `cargo test` — 227 passed, 0 failed (224 + 3 new: the lookup-
failure test, plus 2 for `fetch_shallow` in `git.rs`). `cargo clippy
--all-targets` — clean. Nothing committed; changes left in the working tree.

## 2026-08-27

**Update**: Diagnosed a real-deployment symptom — PRs in Azure DevOps for a
mirror-only branch forked from *another* mirror-only branch (a task branch
off a mirror-only feature branch, itself off round-tripped `main`) show
already-merged commits in the diff. Traced to code: `scan_for_dest_marker`
only recognizes `Setup`/`DestToSource` trailers, which exist only on
round-tripped branches, so a branch forked from a mirror-only sibling always
falls back to the nearest round-tripped marker instead of that sibling's own
mirror — producing a flattened dest chain with no real ancestry in common
with the sibling's separately-mirrored dest branch, and therefore no correct
`merge-base` for Azure's PR diff to compute against.

Decided [decisions/0043](decisions/0043-mirror-only-branches-graft-onto-their-nearest-mirrored-ancestor.md)
— extend the anchor search to every branch with an existing dest ref (not
just `config.branches`), picking the most specific one via `merge_base` +
`graph_descendant_of` (same primitives decisions/0006/0023/0039 already use),
resolved to that branch's dest commit at their real merge-base rather than
its live tip (keeps round-tripped candidates safe too, no special-casing
needed). Ambiguous ties hard-fail, naming both candidates — decided
explicitly in conversation over silently falling back, per this project's
standing no-guessing default. Not yet implemented; no code changed.

**Update**: Implemented decisions/0043 in `src/commands/sync.rs` — new
`dest_anchor_for_branch` (refines `newest_dest_marker_opt_for_branch`'s
baseline against every sibling branch with an existing dest ref) and
`newest_source_marker_at_or_before` (step 5's bounded walk over the winning
sibling's own dest history), wired into both of
`sync_pair_to_dest_with_key`'s call sites — the brand-new-branch arm and
decisions/0039's rewrite-rebuild arm. An `Ambiguous` anchor halts only the
affected branch (decisions/0024's per-branch precedent), not the whole run.
Clarified decision 0043 itself during implementation: candidates whose
merge-base merely *ties* the baseline exactly are excluded before the
ambiguity check, since two unrelated siblings that both tie the baseline
(offering no refinement) are not actually ambiguous — caught by a failing
test, folded back into the decision doc rather than left as an undocumented
implementation detail. Six new tests (real dest-side ancestry assertions,
not just content), `cargo test` (233 passed), `cargo clippy --all-targets`,
and `cargo fmt --check` all clean. Decision 0043 marked `stable`/verified.

**Update**: Code review of the implementation surfaced three real defects,
all fixed:

* Two candidates with the exact same merge-base (equal, not incomparable)
  were reported `Ambiguous` — a plain algorithm bug against decision 0043's
  own definition. Fixed: survivors sharing a `cbase` collapse to one
  representative (lexicographically smallest name) before the domination
  comparison. New test:
  `dest_anchor_for_branch_equal_cbase_siblings_are_resolved_not_ambiguous`.
* `dest_anchor_for_branch` queried `git ls-remote` once per sibling
  candidate per newly-discovered/rewritten branch — O(branch count²)
  subprocesses per run. Fixed: one dest-ref-existence cache per `run()`
  invocation, threaded through, updated in-memory after each successful
  push. While implementing this, a further regression was caught in review
  before commit: a stale cache entry for the branch's own top-of-loop check
  would have survived decisions/0009's `RejectedRefMoved` race-retry,
  defeating it. Fixed by invalidating that branch's cache entry on retry.
  New regression test (written failing first, confirmed it fails without
  the fix, then passes with it):
  `sync_pair_to_dest_recovers_from_a_stale_no_dest_ref_cache_entry_on_a_race_retry`.
* Decision 0043's own "self-corrects on the run after" claim didn't hold:
  once a branch has any dest ref, an ordinary resync never re-invokes the
  anchor search — only a positively detected rewrite of the branch's own
  source history does (decisions/0039). Automatically re-triggering a
  rebuild whenever a sibling's topology merely improves would be a new
  automatic force-rewrite trigger with no signal from the affected branch's
  own developer — exactly the "novel automation" this project's
  operator-intervention default reserves for an explicit decision, not a
  silent add. Decided in conversation to weaken the guarantee instead:
  decision 0043 now states plainly that ordinary resync does not reconsider
  an anchor, self-correction is limited to decisions/0039's existing rewrite
  detection, and documents the operator workaround (`git commit --amend
  --no-edit` / `git rebase --force-rebase` on the misanchored branch). The
  test that used to imply automatic end-to-end correction was renamed
  (`dest_anchor_for_branch_is_stateless_and_finds_a_sibling_mirrored_since_its_last_call`)
  and two new tests added:
  `sync_pair_to_dest_wrong_order_task_does_not_self_correct_on_an_ordinary_resync`
  and
  `sync_pair_to_dest_wrong_order_rewrite_of_task_picks_up_feature_as_the_anchor`.

`cargo test` (237 passed), `cargo clippy --workspace --all-targets
--all-features --locked -- -D warnings`, and `cargo fmt --check` all clean.

**Update**: A fourth review finding on the same implementation: the
equal-`cbase` fix above collapsed a group to one representative branch name
*before* checking whether that specific candidate's own dest history had a
usable marker — so a genuinely correct, more specific anchor held by a
*different* member of the group (chosen out because its name sorted later)
could be silently discarded, falling back to the coarser baseline. Concrete
case: `z-feature` mirrors first at shared commit S; `a-feature` mirrors
second and, since `z-feature` already has a dest ref, anchors directly onto
it rather than re-projecting S — so `a-feature`'s own dest history carries
no marker naming S at all, only `z-feature`'s does. Picking `a-feature`
(alphabetically first) and stopping there finds nothing and silently falls
back, even though `z-feature`'s real anchor was right there.

Fixed by no longer collapsing before step 5: candidates are now grouped by
`cbase` for the domination comparison (unchanged), but every group member
proceeds to step 5, not just one. A candidate with nothing to find is
skipped, not treated as failure — the ordinary shape once this decision's
own recursive anchoring has been running a while, since a later sibling in
a group typically already deferred to an earlier one. If none of a group's
members find anything, the existing safe-degrade to baseline still applies.
If the ones that did find something all agree, that's the anchor. If two or
more disagree — genuinely independent dest-space projections of the same
source-side fork point, only possible when populated without either seeing
the other's dest ref — a new failure mode, `DestAnchor::AmbiguousResolution`,
hard-fails naming every disagreeing candidate and its own resolved anchor,
the same no-guessing default as the existing incomparable-merge-base
hard-fail, just discovered one step later and reported with its own message
(`ambiguous_resolution_message`).

Two new tests reproduce this precisely: the exact z-feature/a-feature shape
above (confirmed to fail against the prior collapse-first logic before the
fix, and pass after), and a genuine `AmbiguousResolution` built from two
independently-seeded dest projections of the same source commit (no way to
construct real disagreement through gitprism's own recursive anchoring,
which converges by construction). decisions/0043 revised again: steps 4–5
now describe grouping and per-candidate resolution instead of
collapse-then-try-one, and Consequences documents the new failure mode.
`cargo test` (239 passed), `cargo clippy --workspace --all-targets
--all-features --locked -- -D warnings`, and `cargo fmt --check` all clean.

**Update**: A fifth review finding on the same implementation: trying every
member of an equal-`cbase` group (the fix above) fetches each one with a
real `git fetch` subprocess, once per group member per branch searched —
with N sibling branches sharing one fork point, later branches inspect
growing groups, roughly `1 + 2 + ... + N` fetches. The same quadratic shape
the step-2 `ls-remote` cache was built to eliminate, reintroduced one
correctness fix later via a more expensive subprocess.

Fixed by widening the existing per-run cache (`DestRefCache`, renamed
`RunCache`) to also remember a fetched candidate's dest tip, not just
whether its dest ref exists — a cache hit in step 5's loop now costs
nothing, a miss fetches once and is remembered for every later lookup this
run, including a later branch's own search landing on the same sibling. The
main sync loop's own dest fetch (for the branch currently being synced, not
a sibling) also populates this cache as a side benefit, since that fetch is
already paid for. A successful push updates both the ref-existence and
dest-tip cache entries directly, without a further fetch.

New test proves the cache is actually consulted, not just present:
`fetch_dest_tip_cached_hits_the_cache_without_fetching_again` calls the
function twice for the same branch, pointing the *second* call at a
deliberately unreachable remote — it must still succeed with the identical
oid, which is only possible if it never touched the remote. Confirmed
failing before the fix (a temporarily disabled cache check reproduces the
exact "fetching ... failed" error) and passing after. decisions/0043
revised: step 5 and Consequences describe the shared cache and note that a
correctness fix touching this search's candidate loop must have its cost
re-checked every time, not assumed preserved. `cargo test` (240 passed),
`cargo clippy --workspace --all-targets --all-features --locked -- -D
warnings`, and `cargo fmt --check` all clean.

**Update**: A sixth review finding, on the test added for the fifth: its
"first" call to `fetch_dest_tip_cached` was described as a genuine miss, but
`sync_pair_to_dest`'s own push-accept path had already cached that branch's
dest tip as a side effect earlier in the same test, via the same fix. The
"first" call was already a hit; the test proved a hit is a hit twice, not
that a miss populates the cache. Fixed by removing the branch's entry from
`run_cache.dest_tip` immediately before that call, so it exercises a real
miss → fetch → insert against the real dest URL before the second call's
hit is checked against a broken one. Confirmed the corrected test still
fails against a temporarily disabled cache-insert-after-miss (the same
"fetching ... failed" error as before) and passes with it restored. No
production code changed. `cargo test` (240 passed), `cargo clippy
--workspace --all-targets --all-features --locked -- -D warnings`, and
`cargo fmt --check` all clean.

**Update**: A full repository review (`docs/2026-08-27_REPOSITORY_REVIEW.md`)
surfaced three more findings against `src/commands/sync.rs`, all reproduced
against a separate worktree of the pre-fix code before fixing, then fixed:

* **F-01**: `mirror_only_rewrite_detected`'s non-shallow special case
  (decisions/0039's "missing boundary object" addendum) misread a stale
  clone as a confirmed rewrite: two ordinary, non-adversarial CI clones for
  the same mirror-only branch finishing out of order — both non-shallow —
  made the older clone force-push dest's tip backwards, passing lease and
  all (the lease only guards concurrent movement, not stale source
  knowledge). `is_shallow()==false` never actually proved this clone's view
  of the branch was *current*, only that it had no shallow boundary.
  Reproduced end to end
  (`sync_pair_to_dest_refuses_to_force_push_dest_backwards_from_a_stale_non_shallow_clone`)
  and fixed: the missing-boundary-object branch now returns `Ok(false)`
  unconditionally, matching the shallow case exactly — decisions/0039
  amended with a dated addendum.
* **F-02**: decisions/0043's sibling-anchoring could extend a brand-new
  branch's dest ref directly onto a *sibling's* dest commit, which carries
  the sibling's own marker, not this branch's — every later resync then
  failed `dest_tip_accounted_for` and bailed permanently, even once the
  branch gained a real commit of its own. Reproduced
  (`sync_pair_to_dest_gives_a_branch_with_no_commits_of_its_own_a_branch_scoped_marker`)
  and fixed via new decisions/0044: before using the anchor verbatim,
  `dest_tip_is_accounted_for` is checked for this exact branch name; if it
  wouldn't recognize the anchor next run, a content-empty, branch-scoped
  marker commit (via the existing `build_dest_commit`) is built on top of
  it first — the same asymmetry decisions/0003 already licenses for
  dest→source's own no-op marker commits, applied to source→dest's
  fallback path.
* **F-05**: two refusal sites decisions/0024/0037/0043's per-branch-halt
  rollout missed — the unconditional "isn't at a point this clone can
  safely build on" bail, and `graft_point`'s "no shared history" merge-base
  failure — stayed fatal `anyhow::bail!`s reachable from a *discovered*
  branch, starving every later-sorted branch (including `main`, whenever it
  sorts after the offending one) of its own turn. Reproduced
  (`run_halts_only_a_dest_native_branch_colliding_with_a_same_named_discovered_branch`)
  and fixed via new decisions/0045: both become the existing per-branch
  `Outcome::Error` + `Ok(true)` pattern for a branch outside
  `config.branches`, unchanged (fatal) for a round-tripped branch.
  `graft_point` changes from erroring on no merge-base to `Result<Option<Oid>>`,
  mirroring `dest_anchor_for_branch`'s own existing idiom for the same
  underlying git failure. The refusal message for a discovered branch also
  no longer claims "dest→source hasn't reflected its content yet" —
  dest→source never runs for a branch outside `config.branches`, so that
  clause never applied there.

All three reproduction tests were run against a `git worktree` of the
pre-fix commit first and confirmed to fail there, then confirmed to pass
against the fix. Three pre-existing tests needed updating for the changed
behavior (a non-shallow "boundary object missing" test now asserts a halt
instead of a rebuild; its shallow counterpart now asserts `Ok(true)`
instead of `Err`; a discovered-branch-with-independent-dest-content test's
assertions follow the new aggregate halted-branch message instead of the
old branch-specific bail text). `cargo test` (248 passed), `cargo clippy
--all-targets -- -D warnings`, and `cargo fmt --check` all clean.

**Update**: The same review's two remaining findings fixed.

* **F-03**: `gitprism resolve --direction source-to-dest` recomputed
  `sync`'s own pending-commit list without ever running decisions/0037's
  per-commit `.gitprismignore` policy pre-pass, so a pending commit whose
  control file disagreed with the pinned policy could still have its clean
  prefix built and pushed to dest before the operator ever reached the
  real conflict `resolve` exists to help with — reopening the disclosure
  path decisions/0036/0037 were written to close. Fixed by making
  `find_control_file_policy_mismatch`/`policy_mismatch_message`
  `pub(crate)` and calling the pre-pass in `resolve.rs`'s
  `start_source_to_dest` (over the full pending list, before any
  build/push) and again in `finish_source_to_dest` (against just the
  commit being resolved, as defense in depth for a `--continue` invocation
  that never runs `start`'s own check). decisions/0037 amended with a
  dated addendum. Test added
  (`source_to_dest_resolution_refuses_to_start_on_a_pending_control_file_mismatch`,
  `src/commands/resolve.rs`), confirmed failing against the pre-fix code
  (the mismatched commit's content reached dest before the later commit's
  real conflict surfaced) and passing after.
* **F-04**: a `DestToSource` marker commit *M* (naming a dest-native
  commit *X*), scoped to whichever branch's dest→source sync imported it,
  is an ordinary ancestor of any branch forked afterward — but
  `marker::verify`'s exact-branch-match requirement (decisions/0025,
  unchanged) meant a *different* branch's loop prevention and
  decisions/0043's step 5 anchor search both rejected it, so a task branch
  forked from `main` after `main` imported a dest-native commit
  re-projected that commit as a duplicate on dest. Fixed via a dated
  decisions/0043 addendum: a `DestToSource` marker, once an ancestor of
  the branch being processed and self-verified against its own recorded
  branch (never the asking branch — `marker::verify` itself untouched),
  now counts for that branch's own loop prevention (new shared helper,
  `loop_prevented`, used by both `build_pending_dest_tip` and
  decisions/0037's own parallel loop-prevention skip) and is usable by
  step 5 as an anchor (new function,
  `newest_dest_to_source_marker_at_or_before`, deliberately narrower than
  `scan_for_dest_marker` — `Setup` excluded, since every branch trivially
  inherits it regardless of name and accepting it here reintroduced a
  false "candidates disagree" ambiguity for two equal-merge-base siblings
  neither of which had its own `DestToSource` marker, caught by the
  existing equal-`cbase` test suite). Two tests added
  (`src/commands/sync.rs`):
  `run_task_forked_from_main_after_a_dest_native_import_does_not_duplicate_it`
  (the full reproduction via `run()`) and
  `build_pending_dest_tip_loop_prevents_a_dest_to_source_marker_scoped_to_another_branch`
  (isolates loop prevention from the step-5 fix by forcing the
  already-documented wrong-order baseline fallback). Both confirmed
  failing against the pre-fix code and passing after; the loop-prevention
  test also confirmed to still fail with only the step-5 fix in place,
  proving it exercises an independent path. `cargo test` (251 passed),
  `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check` all
  clean.

## 2026-08-28 — 2026-08-27 review's P3 findings (F-10, F-11, F-12, F-13, F-14, F-17)

**Update**: Fixed six low/informational findings left open from the
2026-08-27 review.

* **F-10**: `filter_tree` (`src/commands/sync.rs`) judged an entry a
  directory purely by `entry.kind() == Tree`, so a directory-only exclude
  pattern (`vendor-secret/`) silently let a same-named submodule gitlink
  through — `git check-ignore` maps a gitlink to `DT_DIR` too. Fixed by also
  treating `FileMode::Commit` as a directory for exclude-matching, while
  still only ever recursing into real trees; a symlink (`FileMode::Link`) is
  unaffected. decisions/0011 amended with a dated addendum. Test added
  (`filter_tree_directory_only_pattern_matches_a_submodule_gitlink_but_not_a_symlink`),
  confirmed failing against the pre-fix code and passing after.
* **F-11**: the two `let Ok(x) = repo.merge_base(..) else { continue }`
  sites (`already_merged_into_a_landing_branch`, `dest_anchor_for_branch`)
  treated every libgit2 error — corrupt object, I/O failure, not just "no
  shared history" — as the benign case. Narrowed to
  `error.code() == git2::ErrorCode::NotFound`; any other error now
  propagates via a `context`-wrapped `return Err(...)`. Existing tests
  already cover the `NotFound` path continuing; a unit test fabricating a
  genuine non-`NotFound` `merge_base` failure was not added; F-04's
  regression test in `mirror_only_rewrite_detected` already demonstrates the
  same corrupt-object injection technique against a different call site.
* **F-12**: `resolve.rs`'s `start_source_to_dest` swallowed state-ref
  delete/`remove_dir`/`worktree remove` cleanup failures with `let _ =`.
  `setup.rs`'s `with_recovery_failures`/`RecoveryError` (already used for
  setup's own rollback aggregation) made `pub(crate)` and reused for all
  three cleanup sites; the inline ref-delete closure promoted to a named
  `delete_resolve_state_ref` for direct testability. Two tests added
  (`src/commands/resolve.rs`):
  `delete_resolve_state_ref_reports_a_real_deletion_failure_instead_of_swallowing_it`
  (an unwritable refs directory deterministically fails deletion, no timing
  race) and
  `start_source_to_dest_reports_a_worktree_add_failure_without_a_spurious_recovery_wrapper`
  (confirms the ordinary case — cleanup succeeds — isn't wrapped in a
  recovery message). A full `start_source_to_dest` reproduction of the
  `remove_dir`-fails-because-non-empty shape the review's example described
  was not attempted: the reserved directory's path is randomized
  (pid+nanosecond timestamp) and only guaranteed empty at the moment
  `reserve_resolution_worktree_path` creates it, so reliably populating it
  before the cleanup call without either racing the real `git worktree add`
  subprocess or mutating the process-global temp directory (unsafe under
  `cargo test`'s parallel execution) was judged infeasible.
* **F-13**: `list_source_branches` (`src/commands/sync.rs`) failed the
  entire run on any local branch with a non-UTF-8 name. Now returns such a
  branch separately (`SkippedSourceBranch`) instead of via `?`, and `run`
  reports it as a per-branch `Outcome::Warning` (decisions/0024's
  precedent) before either phase starts, then continues. `validate_branch_name`
  failures are unchanged (still a hard error) — out of this finding's scope.
  cfg(unix) test added
  (`list_source_branches_warns_about_and_skips_a_non_utf8_branch_name`)
  using a `packed-refs` entry with raw invalid-UTF-8 bytes, since macOS's
  filesystem itself rejects a loose-ref filename with invalid UTF-8 bytes
  (confirmed empirically) — `packed-refs`' content isn't validated by the
  filesystem, only by git.
* **F-14**: `sync`/`resolve`'s `run`/`run_with_direction` validated
  `GITPRISM_STATE_KEY` before `Repository::discover`, so a wrong cwd
  reported a state-key error instead of "not a git repository." Reordered
  in both. Tests added in both modules
  (`run_reports_the_repository_error_for_a_wrong_cwd_not_the_state_key_error`);
  note `marker::load_key` uses a fixed key under `#[cfg(test)]` (so unit
  tests never actually hit a real key-validation failure either way) — the
  tests confirm the required outcome (repository error, no key-error text)
  but can't flip on the reorder alone within this suite; verifying the
  ordering as it manifests in a release build would need an integration
  test spawning the compiled binary, which this project doesn't have.
* **F-17**: setup's detached-HEAD hard-fail
  (`src/commands/setup.rs`) said "already has commits and/or branches,"
  contradicting decisions/0023 (existing branches are reconciled, not
  rejected). Reworded to name the real condition. Test added
  (`run_fails_loudly_with_a_detached_head_naming_the_real_condition`), since
  none previously asserted this message.

`cargo test --workspace --all-features` (258 passed), `cargo clippy
--workspace --all-targets --all-features -- -D warnings`, and `cargo fmt
--all -- --check` all clean.

## 2026-08-28 — sync.rs split into submodules; test fixtures deduplicated (P2)

**Update**: Implemented the 2026-08-27 review's P2 refactor (§10/§11):
behaviour-preserving split of `src/commands/sync.rs` (12054 lines). Production
code (~3.1k lines) is now `src/commands/sync/mod.rs` (orchestration — `run`,
the two per-branch loops, branch listing, the build/push helpers) plus
`sync/marker_scan.rs` (the shared first-parent marker revwalks), `sync/anchor.rs`
(decisions/0043/0044's dest anchor search, `RunCache`), `sync/local_advance.rs`
(dest→source's local ref preflight/compare-and-swap), `sync/policy_check.rs`
(decisions/0037's per-commit control-file check), and `sync/filter.rs`
(`filter_tree`). The pure alias `newest_dest_marker_opt_for_branch` was
removed; its one caller now calls `scan_for_dest_marker` directly. The three
near-identical marker revwalks were moved as-is, not unified into one
generic walker — their accept predicates and starting points differ enough
that collapsing them wouldn't obviously be behaviour-preserving.
`resolve.rs`'s `use` paths were updated for the items that moved into a
submodule; everything that stayed directly in `mod.rs` kept its old
`crate::commands::sync::*` path.

The crate is a binary with no `lib` target, so the ~8.9k lines of inline
`#[cfg(test)] mod tests` moved to `src/commands/sync/tests/` (`mod.rs` plus
`source_to_dest.rs`, `dest_to_source.rs`, `anchor.rs`, `local_advance.rs`,
`policy_check.rs`, `filter.rs`, `run_entrypoint.rs`, and `limit_tests.rs` —
named to avoid shadowing `crate::limits`, since `mod limits;` would otherwise
win module-name resolution over the glob-imported crate module for every
descendant). A new `src/testutil.rs` (`#[cfg(test)] pub(crate) mod testutil;`
in `main.rs`) now holds the fixtures that were byte-for-byte (or near enough)
duplicated between `sync`'s and `resolve`'s own test modules:
`bare_repo_with_a_commit_on`, `write_config`, `bare_source_remote_seeded_at`,
`source_grafted_onto`, and a new `checkout_head_exact` factored out of
`resolve`'s own copy. Two divergences were kept separate rather than forced
together: `resolve`'s `add_commit` does a real, forced checkout (plus the
decisions/0034 control-file restore) after each commit, because its
cherry-pick is a real `git` subprocess that refuses to run against a stale
working tree, while `sync`'s own commit fixtures never need that (their
merge/cherry-pick work happens entirely against the object database) and
instead opportunistically refresh the checkout via their own
`refresh_checked_out_branch`; and `setup`'s own `repo_with_a_commit_on`/
`commit_on_top`/`write_config` stayed local to `setup.rs` — its "dest"
fixture is deliberately non-bare (`setup` only ever fetches from dest, never
pushes to it) and its config has no `[source]` section at all, so forcing
either onto the shared shapes would have changed what's being tested, not
just deduplicated it.

`#[test]` count is unchanged at 292 across the crate (112 of them under
`commands::sync::tests`) before and after both commits. `cargo test
--workspace --all-features`, `cargo clippy --workspace --all-targets
--all-features -- -D warnings`, and `cargo fmt --all -- --check` all clean
after each commit.

File/line references in `design/decisions/` and this log that pointed at
`src/commands/sync.rs` paths were updated to the new file (and, where
precisely known, the new line) — decisions/0011, 0018, 0019, 0020, 0023
(except its pre-existing, unrelated `trailer_value` inaccuracy, left alone),
0024, 0035, 0036, 0037, 0038, 0039, 0040, 0041, 0042, 0043, 0044, 0045, and
this file's own 2026-08-19/20/21 entries. A citation whose exact new line
wasn't independently re-verified is marked "at the time" rather than given a
guessed number. Some of this file's older, deeply narrative entries (e.g.
"Six tests added to `src/commands/sync.rs`") were left as plain historical
record — they describe the file as it was on that date, before this split
existed, not a live reference.

## 2026-08-28 — document the Git child environment (0031 addendum)

**Update**: [decisions/0031](decisions/0031-centralized-git-process-runner.md) gained an addendum tabulating every environment variable and forced `-c` setting `git_command()` applies — the three scrubbed `GITPRISM_*` variables, `GIT_TERMINAL_PROMPT=0`, the new `GIT_PROTOCOL_FROM_USER=0` + `-c protocol.file.allow=always` pair (review F-20), `-c credential.interactive=true` (review F-16), `GIT_EDITOR=true` on cherry-pick, and the policy committer identity on commit-creating calls — plus the test-only `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_NOSYSTEM` isolation. Future overrides update that table and the README paragraph together.

## 2026-08-28 — review F-15 (resolution worktree under `temp_dir()`) left as is

**Decision**: Not changing the worktree location. Conflicts are never resolved on the CI runner (a conflict fails the pipeline, decisions/0007); resolution happens on a workstation and is expected to take hours, not the days a tmp-aging cleaner needs to become a factor. A swept worktree fails closed ("worktree not registered") and the state ref survives, so the worst case is redoing a short manual merge. Revisit only if resolution turnaround changes.

## 2026-08-28 — exact authenticated mappings replace global anchor inference

**Decision**: Added
[decisions/0046](decisions/0046-dest-anchors-come-from-exact-authenticated-mappings.md),
superseding decisions/0043's global sibling `merge_base`/ancestry comparison
for destination-anchor selection. A production workflow — round-trip a
`develop` change, merge it into a round-tripped feature, then rebase a
mirror-only task onto that feature — halted because unrelated mirrored refs
produced incomparable merge-base groups even though the developer's operation
was routine. Gitprism will instead reconstruct a bounded in-memory exact
source→dest mapping index from the authenticated `SourceToDest`, `Setup`, and
`DestToSource` markers already stored in Git, walk each branch first-parent to
its nearest mapped ancestor, and process source branches by increasing distance
from known mapping state so a parent projected earlier in the same CI run is
immediately available to its children. No database, Git notes, dedicated mapping
refs, persistent runner cache, or developer command is added. Content-empty
branch-marker aliases and comparable exact mappings normalize automatically;
only incomparable canonical dest mappings for the same nearest source OID remain
a genuine operator boundary. The decision includes the TDD implementation and
verification plan; code is not changed yet.

## 2026-08-28 — implement exact authenticated mapping anchors (0046)

**Update**: Decision 0046 landed on branch
`codex/exact-mapping-anchors`. The implementation adds a bounded per-run
authenticated mapping index, nearest first-parent anchors for new and rewritten
mirror-only branches, immediate index updates for successful projections
(including intermediate generated commits), and deterministic distance-based
parent-before-child scheduling. Existing fast-forward, force-with-lease,
round-trip, rewrite, conflict, and policy safety behavior is preserved. The
production-topology regression and parent-before-child scheduling regression
both pass.

Local final gates passed: `cargo fmt --all -- --check`; `cargo test
--workspace --all-features --locked` (288/288); `cargo clippy --workspace
--all-targets --all-features --locked -- -D warnings`; and `cargo build
--release --locked`. GitHub pipeline status is not recorded here.

## 2026-08-31 — review of the 0046 implementation branch; bounded-completeness tradeoff remains

**Update**: A code review of `codex/exact-mapping-anchors` confirmed seven
correctness/availability findings and three cleanups against the 0046
implementation. The concrete correctness and cleanup fixes are implemented on
the branch, each behavior change failing-test-first; the scan-horizon finding
exposes an architectural tradeoff that still needs an owner decision, recorded
below. Correctness: a mirror-only force rebuild now invalidates
the replaced dest chain's index entries (no same-run resurrection of an
orphaned projection); index scans self-verify markers against the marker's own
recorded branch and scan dest refs that actually exist, so a deleted branch's
mappings still contribute (closing a silent content-loss path 0046's text
already promised); mapped dest OIDs are existence-checked before use (a
missing canonical object causes a per-branch halt rather than walking past a
potentially content-bearing DestToSource marker, never a run abort or crash);
and a branch's own-only stale projection no longer competes against a genuine
alternative during its rewrite rebuild. Availability/scale: reconstruction
dedups shared first-parent history via a run-wide visited set, treats
`MAX_MARKER_SCAN_COMMITS` as a per-scan truncation horizon and conservatively
refuses mapping lookups against any incomplete index (which may repeat while
history remains beyond the horizon), records
post-push mappings infallibly (a run can no longer fail after dest was
mutated), and schedules by computing each remaining branch's distance once per
round. Marker scans size-gate before parsing and parse once (`verify_self`).
The mislabeled loop-prevention test was renamed to state what it proves and a
genuine cross-branch loop-prevention regression test was added. Behavior
adjustments to scan bounds are recorded as a dated addendum in decision 0046.

The follow-up review also made truncation conservative for exact lookups (a
visible mapping cannot hide a contradictory mapping beyond an incomplete
horizon), replaced force-rebuild invalidation's per-mapping ancestry queries
with one bounded ancestry walk planned before push and applied infallibly
after acceptance, and raised `ls-remote --heads` to the fixed parse-output
limit so the declared 4,096-branch boundary is reachable. Added regressions
covering missing-object invalidation, the content-loss rewrite path, and the
remote branch boundary.

Local final gates passed: `cargo fmt --check`; `cargo test` (320/320);
`cargo clippy --all-targets -- -D warnings`; `cargo build --release --locked`.

## 2026-08-31 — second review of the exact-mapping implementation incorporated

Ten findings from a second review of the decisions/0046 implementation branch,
all confirmed by the project owner against the branch, were resolved and
recorded as a dated Addendum 2 in
`design/decisions/0046-dest-anchors-come-from-exact-authenticated-mappings.md`
(Findings E–P). Four were availability regressions against 0046's own
Addendum 1 direction: the implementation had introduced three fresh whole-run
abort sites and left one post-push bookkeeping call fallible, in a module whose
decision text had already settled that bounds are horizons and that a run
never fails after dest has been mutated.

The shape rule the addendum states, and which decided all four: a per-branch
fact — a branch's own history, its own dest ref, its own rewrite — is a
per-branch halt; reconstruction's *completeness*, which every branch's lookup
depends on, is a whole-run fact and stays one.

* **E** — force-rebuild invalidation no longer walks the whole replacement DAG
  with a `MAX_MARKER_SCAN_COMMITS` bail (which aborted the run before the push
  on any dest reaching 100,000 reachable commits). It queries reachability per
  distinct destination via `graph_descendant_of`, memoized, existence-gated
  with `find_commit` first so a missing object is stale by definition. No limit
  reachable from a force-rebuild path can abort a run.
* **F** — the dest branch listing became a horizon. `git::remote_branch_names`
  returns `RemoteBranchListing { names, truncated }` instead of bailing at
  `MAX_SOURCE_BRANCHES`, and a truncated listing taints exact lookups through
  the new `MappingIndex::note_incomplete_reconstruction`, the same conservative
  refusal a truncated history scan already produces. A dest with more than
  4,096 branches now syncs already-mirrored branches normally.
* **G** — the list/fetch race, resolved by failure class rather than by
  convenience. On any reconstruction fetch failure the dest listing is
  refreshed once per run; a branch absent from a *complete* refreshed listing
  was deleted in the window and is recorded non-existent and dropped, since the
  recovered state is complete. Every other failure (auth, network, transport,
  or a still-advertised ref) propagates with its original context: skipping it
  would leave the global index silently incomplete while every other branch's
  lookup still believed it complete.
* **H** — `record_pushed_dest_commit` and `record_built_mapping` return `()`;
  no `?` remains after an accepted push, making Addendum 1's "always succeeds"
  claim true rather than aspirational.
* **I** — a branch whose distance is `None` is asked once per run, not once per
  round, on the confirmed invariant that a branch able to gain a mapping from
  another branch's push already has that push's prerequisite anchor in its own
  ancestry. `Some` distances are still recomputed every round.
* **J/K** — non-existence is cached from the same listing (suppressed when
  truncated, where absence proves nothing); the dead `RunCache::dest_tip` cache
  and `fetch_dest_tip_cached` are deleted, with the retained per-branch fetch
  documented as decisions/0040 lease freshness rather than left looking like an
  oversight.
* **L** — `loop_prevented` collapses to one `marker::verify_self` call; its
  `branch` parameter was dead once the equivalence was verified against
  `verify_parsed`, and dropped from `find_control_file_policy_mismatch` too.
* **M/O** — the test wrapper never retains another branch's index; one test
  name now states what it proves.
* **N** — decisions/0043 carries this repository's supersession signposting
  (blockquote, inline clause notes, trailing section, index prefix), matching
  decisions/0036 and 0038. Its problem statement is explicitly not superseded —
  it is 0046's Context.
* **P** — Addendum 1's "not a lifetime entry ceiling" is narrowed in place.
  The constant bounds reconstruction work per run, but because every generated
  dest commit adds one permanent authenticated mapping, a repository past the
  horizon truncates on every subsequent run and its new branches and detected
  rewrites halt until an operator acts. Accepted tradeoff, now stated as an
  operational consequence rather than only as the constant's scope.

Local final gates passed: `cargo fmt --check`; `cargo test --locked`
(327/327); `cargo clippy --locked --all-targets -- -D warnings`;
`cargo build --release --locked`.

**Investigated and dropped — no decision recorded.** Finding M's test-wrapper
work suggested that `scan_source_history`/`scan_dest_history` propagating a
revwalk error (`oid.context(...)?`) made an ordinary `--depth=1` CI clone abort
the whole run. Before recording that as a decision, the project owner required
it be proven through `run()`. It was tested directly and **disproven**
(git2 0.21.0, bundled libgit2 1.9.6):

* A genuine `--depth=1` clone opened the way a real process opens it — a fresh
  `Repository::discover` at startup — walks cleanly. A `Revwalk` built exactly
  like `first_parent_walk` yields the shallow tip and ends without error;
  libgit2 respects `.git/shallow` correctly. `reconstruct_mapping_index`
  returns `Ok`, and `run()` against a shallow clone shows no `git2::Error` in
  its chain at all — only decisions/0045's ordinary per-branch mirror-only
  refusal.
* The `NotFound`/`Odb` error that prompted the claim is a **stale-handle
  artifact of the test fixture**: `fresh_clone_of_branch` reuses a
  `Repository` handle opened *before* the external `git fetch --depth=1`
  subprocess wrote `.git/shallow`, so libgit2's cached state predates the
  graft. Not reachable by a real gitprism process.
* A genuinely unreadable ancestor object (`chmod 000`) *does* abort the whole
  run at that same call site, handle-independently — but with `class=Os`,
  `code=Locked`, not `NotFound`. So the proposed "treat `ErrorCode::NotFound`
  while scanning as a horizon" would not have covered the one real hazard, and
  the case it would have covered does not occur in production.

Propagating a corrupt or unreadable object store is left as-is: it is exactly
the operator-intervention case AGENTS.md prefers, and degrading it to a
truncation horizon would convert genuine repository corruption into a silent
partial index.

Consequence for Finding M: the test wrapper's `unwrap_or_default()` was
accommodating a fixture artifact, not a real limitation. Done:
`tests::fresh_clone_of_branch` now reopens the repository after the external fetch
subprocess, before any use of the handle; all three of its callers
(`src/commands/sync/tests/anchor.rs`) behave identically under the reopened
handle. `tests::sync_pair_to_dest` propagates reconstruction errors with `?`,
restoring Finding M's original intent. A new regression,
`run_halts_a_mirror_only_branch_through_a_genuine_depth_1_clone_without_a_git2_error`
(`src/commands/sync/tests/run_entrypoint.rs`), calls `run()` itself — not the
wrapper — against a genuine `--depth=1` clone of a mirror-only branch whose
boundary object is missing, and asserts `run()` reaches decisions/0045's
per-branch halt (the aggregate "one or more branches halted" error) with no
`git2::Error` anywhere in the returned error's chain, and that dest is left
exactly as the previous sync produced it.

## 2026-08-31 — third review's malformed-ref findings fixed (M-01, M-02 / 0047)

The 2026-08-31 repository review (`docs/2026-08-31_REPOSITORY_REVIEW.md`), once
checked against the tree and the decisions, left two real findings, both about
what happens when a ref name isn't valid UTF-8. Neither challenged an existing
decision; both were the code failing to hold one.

* **M-01 — the source branch budget didn't count what it couldn't parse.**
  `list_source_branches` checked `source_branches.len()` against
  `MAX_SOURCE_BRANCHES`, but a non-UTF-8 branch name goes to `skipped`, not to
  `source_branches`, so it consumed no budget: a repository with more than
  4,096 non-UTF-8 refs drove enumeration, allocation and warning output past
  decisions/0032's declared bound. The loop now counts every enumerated branch
  (`.enumerate()`), parseable or not. Boundary semantics are unchanged —
  exactly `MAX_SOURCE_BRANCHES` accepted, the next one bails with the same
  message — and `skipped` is bounded as a consequence. Two regressions in
  `src/commands/sync/tests/limit_tests.rs`: one exceeding the bound with
  *only* non-UTF-8 packed refs, one holding the boundary exactly with a mix,
  asserting `branches.len() + skipped.len() == MAX_SOURCE_BRANCHES`.

* **M-02 — the dest listing invented names it then failed to fetch.**
  `git::remote_branch_names` read `git ls-remote --heads` stdout through
  `String::from_utf8_lossy`, so an undecodable advertised ref became a U+FFFD
  name that `git2::Branch::name_is_valid` accepts. It was recorded as an
  existing dest ref, fetched, failed (no such ref exists), and — because the
  refresh path repeated the same lossy conversion and still saw it listed —
  propagated as a whole-run abort. One malformed ref on dest denied every
  branch its sync, and decisions/0030's own "reject, never transform" rule was
  being broken at the one boundary where dest's ref names enter gitprism.

  Recorded as
  `design/decisions/0047-an-undecodable-dest-ref-makes-the-listing-incomplete.md`
  before implementation, since skip-vs-fail is a policy choice, not a bug fix.
  The listing is now parsed as bytes; an undecodable name is dropped and marks
  the listing **incomplete** — decisions/0046 Addendum 2, Finding F's existing
  signal — so reconstruction taints its exact lookups and the run degrades to
  per-branch refusals instead of aborting. The two rejected alternatives are
  argued in the decision: skipping silently would reopen Addendum 1's
  "a visible mapping hides an unscanned contradiction" hole, and failing the
  listing outright would keep the very asymmetry Finding F rejected — dest's
  ref names are not something a source-side operator can necessarily fix.

  `RemoteBranchListing.truncated: bool` became
  `incomplete: Option<ListingIncomplete>` so the per-branch refusal names the
  real cause rather than always claiming a branch-limit horizon. A name that
  *decodes* but fails `validate_branch_name` keeps decisions/0024's silent
  skip, listing still complete: gitprism has fully read and judged it.

The parsing loop was then extracted into a pure `parse_ls_remote_heads(&[u8])`
— a behaviour-preserving test seam, with the three subprocess-level tests left
untouched as proof it is wired up. It exists because 0047's decodable-but-
invalid case cannot be provoked end to end: Git will not advertise a ref whose
name `validate_branch_name` rejects, so that clause was otherwise untestable.

Release gates on the finished tree: `cargo fmt --all -- --check`,
`cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`,
and `cargo test --workspace --all-features --locked` all clean at 335 passing,
up from 328.

The review's other findings needed no code. H-01 (Git hooks/config as a
code-execution boundary) is decisions/0029 working as designed and already
documented in the README; a hardened subprocess mode would reopen that decision
and is not an incidental remediation. L-01 (no Windows equivalent of
`limits.rs`'s Unix dev/ino and hard-link checks) and the release-provenance item
stay open as P2/P3. The review also confirmed the 2026-08-28 sync split is
finished work: `sync/mod.rs` is the intended orchestration residue, and the
three marker revwalks stay unmerged for the reason recorded then.

## 2026-08-31 — M-03: an undecodable dest ref no longer blocks deleted-ref recovery

A follow-up review of the M-02 fix found that it had traded one availability
failure for a smaller one. `fetch_dest_head_for_reconstruction` recovers from a
failed fetch by re-listing dest and treating a now-unlisted branch as deleted
(decisions/0046 Addendum 2, Finding G), but decisions/0047 gated that recovery
on the listing being complete *for any reason*. One unrelated undecodable ref
therefore disabled it, so a valid branch genuinely deleted between the listing
and its fetch aborted the whole run.

The two causes are not equivalent for the claim "dest has no branch by this
name". The branch-limit horizon stops the scan, so absence is unprovable. An
undecodable ref does not stop the scan, and its bytes can never equal a
valid-UTF-8 branch name, so absence of a distinct valid branch stays fully
established. Recorded as an addendum to decisions/0047, which also corrects
that decision's own point 3 ("both causes suppress the negative existence claim
identically" was the wrong instruction).

Implementing it exposed a second defect in the M-02 code: the parser recorded
only the *first* incompleteness cause, so an undecodable ref followed by the
branch limit reported only the undecodable ref — under which the new predicate
would have approved an absence claim despite a real unscanned horizon. A
single-cause enum cannot express the distinction safely, so
`Option<ListingIncomplete>` became `ListingCompleteness { branch_limit,
undecodable_ref }`, carrying both, with `can_establish_absence()` (false only
under the horizon) and a `describe()` that names every cause. The global
mapping-index taint still applies under either cause: an undecodable dest
branch may carry markers for a source commit already observed, which is what
that taint exists for. Only the per-branch absence claim is separable.

`reconstruct_mapping_index`'s negative-existence seeding makes the same absence
claim, so it uses the same predicate — restoring, for this input class, what
that site did before decisions/0047, without the fabricated name.

Two tests were needed, not one, and the first attempt at the second one was
wrong. The seeding site records a never-advertised branch as non-existent
*before* the per-branch loop, so a reconstruction-level test of the deletion
race never reaches the fetch path at all: reverting the recovery gate left that
test passing. The real coverage calls `fetch_dest_head_for_reconstruction`
directly against a dest carrying both a deleted `target` and an unrelated
undecodable ref, and was verified to fail against the reverted gate. The
reconstruction-level test stays, describing what it actually proves (absence
still seeded, no abort, index still tainted). The parser's two-cause case has
its own regression.

Gates on the finished tree: fmt, clippy `-D warnings`, `cargo test` at 338
passing (up from 335), and `cargo build --release --locked`, all clean.

## 2026-09-03 — dest→source resumes from the newest authenticated boundary (0048)

**Decided [decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)**,
step 3 of `docs/plans/2026-09-02/CODE-001-dest-to-source-boundary.md`, fixing
the 2026-09-02 repository review's CODE-001 (HIGH/P0): a branch cut from a
round-tripped branch after `setup`, later added to `config.branches`,
inherits only the parent's `Setup` graft in its own first-parent history, so
`pending_dest_commits` (`src/commands/sync/mod.rs`) resumes from dest's tip
at setup time — every dest commit since, including commits gitprism itself
mirrored from the parent branch, becomes pending, and each hard-stops the
branch on a phantom conflict once it collides with the parent's own already-
synced content. `setup` refuses to re-graft such a branch (it already carries
an inherited `Setup`/`DestToSource` marker), so there was no supported
recovery. Reproduced by execution in the review's Appendix.

The boundary becomes the newest commit on dest's first-parent line that is
either B1 (today's `Setup`/`DestToSource` marker boundary, unchanged) or B2
(a `SourceToDest` marker commit, self-verified against its own recorded
branch via `marker::verify_self`, whose source counterpart is an ancestor of
source's current tip via `graph_descendant_of`). B1 stays a precondition,
checked before any dest-side walk for B2 runs, so a dest branch force-rewound
behind an already-imported commit is refused exactly as today rather than
silently accepted — the first draft of the plan missed this and was revised
before this decision was written (plan's own revision history). Loop
prevention inside `pending_dest_commits` stays scoped to the branch's own
name; widening it to `verify_self` would drop a fast-forwarded sibling
branch's independent content instead of reflecting it back (scenario 3 in the
plan). Rejected deriving the boundary from decisions/0046's mapping index,
built only after dest→source runs by that decision's own ordering.

`design/decisions/index.md` gains the 0048 entry; no code changed. Step 4
implements `marker_scan::dest_to_source_boundary` and wires it into
`pending_dest_commits`.

## 2026-09-03 — step 4 code review: B2 needed no dest-native commit beneath it (0048 amendment)

A code review of step 4's implementation found the B2 predicate as decided
insufficient: `verify_self` plus `graph_descendant_of(source_tip,
counterpart)` alone only proves the *candidate commit's own* source
counterpart is reachable — not that everything beneath it, on *this*
branch's own dest history, was ever imported. The "Why" section's
`dest_tip_accounted_for` argument only holds for the branch a marker
commit was actually pushed for, not for an arbitrary later branch
mirror-aliased onto the same dest commit. Reproduced end to end via
`sync::run`, no hand-crafted markers: a dest-native commit imported on one
branch, then a later branch mirror-aliased past it, left the later
branch's own dest-native content — a customer commit added after the
alias — silently unreflected, with `sync` reporting "nothing new to
reflect back."

Specified as an amendment to
[decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
— found flawed and superseded by the corrected model (below) before it was
ever committed to the file itself.
A B2 candidate now also needs no dest-native commit — one that isn't
itself a valid, self-verified `SourceToDest` marker — sitting strictly
between B1 and it; `marker_scan::dest_to_source_boundary` finds the newest
qualifying candidate within the contiguous run of markers starting
immediately above B1, and the first dest-native commit in that run ends
it. A related gap in the same review — the walk is first-parent-only but
its B1 precondition checks full ancestry, so a B1 reachable only via a
non-first-parent merge could run the walk off dest's history with a raw
error — is fixed alongside: the walk now bails clearly, naming
decisions/0019's first-parent limitation, once it exhausts dest's
first-parent line without reaching B1.

A regression test
(`dest_to_source_does_not_drop_dest_native_content_beneath_a_cross_branch_mirror_marker`
in `src/commands/sync/tests/dest_to_source.rs`) reproduces the review's
scenario end to end and was verified to fail against the pre-amendment
code with exactly the reported symptom. Scenario 4's existing test
(`dest_to_source_resumes_from_its_own_import_marker_when_nothing_new_has_landed`)
had a comment claiming it caught a missing B1 lower bound; verified false
(disabling the bound still fails the fixture, but earlier, and for the
new first-parent-line reason above, not by silently resuming from an
older marker) — the comment now says so, and a dedicated unit test
(`ignores_a_qualifying_b2_shaped_marker_below_b1` in `marker_scan.rs`)
isolates the lower bound itself.

Gates on the finished tree: fmt, clippy `-D warnings`, `cargo test
--workspace --all-features` at 356 passing (up from 354), and `cargo build
--release --locked`, all clean.

## 2026-09-03 — 0048's dest-native-disqualification amendment itself corrected

The project owner reviewed the previous entry's amendment and found it also
wrong, before any of it was committed: "unimported dest-native commit" is
narrower than the real invariant. Disqualifying *any* dest-native commit
between B1 and a B2 candidate cannot distinguish one source has already
imported (via a marker reachable from `source_tip` that lives on a different
branch's dest line) from one it hasn't — so it stops the frontier at the
first native commit unconditionally, reintroducing CODE-001's own headline
symptom for any branch descended from a parent that has imported dest-native
content, exactly the scenario this decision exists to fix. It also had no
way to name a bare dest-native `dest_tip` (with nothing later) as a boundary
at all.

[Decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
is rewritten in place (Decision, Why, Consequences, and a new Rejected
alternatives section) to the corrected model: the boundary is the end of the
longest contiguous prefix of dest's first-parent line past B1 for which every
commit is proven **represented** in `source_tip` — a `SourceToDest` marker
represented via its own counterpart's reachability (case 1, unchanged from
the first round), any other commit (dest-native, or an invalid/unauthenticated
marker) represented only via a self-verified `DestToSource` marker reachable
from `source_tip`, regardless of its own recorded branch, naming that exact
dest oid (case 2, new). The walk stops at the first unrepresented commit; the
boundary is the commit before it, which may now be an accepted dest-native
commit, not only a marker. This is the same branch-agnostic-authentication/
branch-specific-reachability invariant decisions/0043's 2026-08-27 addendum
(F-04) already established for the mirror-image problem, cited directly.
Both rejected rounds — the bare ancestor check and the blanket
disqualification rule — are recorded in the decision's new "Rejected
alternatives" section with the worked `source: s3 ── M(C0)` /
`dest: C0 ── D(s3)` example showing why case 1 alone under- and
over-shoots depending on branch-cut timing. Four required test scenarios
(the two branch-cut timings around `M(C0)`, `dest_tip == C0` with no later
marker, and an authenticated `SourceToDest` marker unreachable from this
branch's own `source_tip`) are specified in the decision for the
implementation rework.

`design/decisions/index.md`'s 0048 entry is updated to match. Decision-only
change: `src/commands/sync/marker_scan.rs` and its tests still encode the
now-rejected round-2 rule as of this entry; rewriting them against the
corrected model is CODE-001 step 4's rework, not done here.

## 2026-09-03 — step 5: source→dest's own safety check widened to agree with 0048 (audit closed)

CODE-001 step 5 audited the one remaining `newest_dest_marker` caller,
`anchor::dest_tip_accounted_for`'s case 3 (`src/commands/sync/anchor.rs`) —
source→dest's own "is dest's tip safe to build on" check. A code review of
step 4 had already reproduced the gap this step exists to close: a
promoted branch whose dest→source pass finds `dest_tip` represented purely
via decisions/0048's case 2 (an inherited marker naming it exactly, no
case-1 marker of `dest_tip`'s own) writes nothing new to source, so B1 never
moves — and case 3, comparing only against B1, then refused the *same run's*
source→dest pass for the same branch. The promoted branch round-tripped
dest→source but not both directions in one run, which is what `setup`'s
refusal was supposed to have a real path to via `sync`.

Fixed, but not by editing `dest_tip_accounted_for`'s case 3 directly, as the
plan's own wording suggested. `dest_tip_accounted_for` is also
`branch_scoped_dest_tip`'s fixpoint check (decisions/0044's F-02: does a
branch anchored on a sibling's own dest commit need a branch-scoped marker
of its own, or does that commit already carry this branch's identity) — a
question that must stay branch-scoped. Decisions/0048's case 1/case 2 are
deliberately branch-*agnostic* (`marker::verify_self`); folding the
represented-prefix walk into case 3 directly let a branch anchored on a
sibling's own marker (e.g. a task branch forked from a mirror-only feature
branch with no commits of its own) wrongly conclude the sibling's marker
already satisfied its own identity, so it never got a marker of its own —
breaking later branch-scoped scans that depend on one existing. Caught by
execution, not inspection: two existing tests regressed —
`sync_pair_to_dest_gives_a_branch_with_no_commits_of_its_own_a_branch_scoped_marker`
directly, and `mirror_only_branch_later_added_to_config_branches_only_reflects_dest_native_commits`
downstream (a promoted branch's own earlier mirror silently reused a
sibling's marker, `newest_source_marker` later found nothing branch-scoped
for it, fell back to the graft, and replayed already-mirrored source content
into a same-line conflict).

The fix instead adds a separate function, `dest_tip_represented_in_source`,
consulted only by `dest_resume_point_for_branch` (source→dest's safety
question) alongside the unchanged `dest_tip_is_accounted_for`: it re-checks
B1's ancestor precondition directly (so an ordinary "not accounted for yet"
stays today's per-branch `None`, not a whole-run error) and then reuses
`dest_to_source_boundary` verbatim — `dest_tip` is safe exactly when the
walk's own boundary is `dest_tip` itself. `branch_scoped_dest_tip` and
decisions/0039's `mirror_only_rewrite_detected` are deliberately left
consulting only the original, branch-scoped `dest_tip_accounted_for` — the
latter also because a round-tripped branch never reaches its rewrite-rebuild
arm regardless. [Decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
gains a Consequences note recording this split and why it isn't folded into
the shared predicate.

Verified by execution: a new end-to-end test
(`sync_pair_to_dest_accepts_a_dest_tip_represented_only_via_case_two`, dest→source
then source→dest for the same branch in one `run`) fails with source→dest's
"isn't at a point this clone can safely build on" refusal before the fix and
passes after, with dest's tip genuinely advancing past the represented
dest-native commit to carry source's own later content too. A second,
negative unit test on the `dest_resume_point` seam confirms the widening
still refuses a case-1-qualifying marker sitting on an *unimported*
dest-native commit, matching `marker_scan`'s own equivalent walk-level test.

A second review pass, before any of the above was committed, found the
widening itself unsafe for a different shape: decisions/0048's own
scenario 2 (dest `hotfix` cut from dest `main` at `main`'s own mirror
commit, nothing of `hotfix`'s own on either side) plus a same-run
source→dest pass — a combination scenario 2's existing test never
exercised. `dest_tip_represented_in_source`'s walk is branch-agnostic by
design and finds `main`'s own mirror fully "represented" regardless of
whose branch name it carries, but `dest_resume_point_for_branch`'s other
half, `newest_source_marker`, is branch-scoped and finds nothing on
`hotfix`'s own line — falling back to the graft and replaying `main`'s
already-mirrored source content onto `hotfix` as new, hitting the same
same-line conflict CODE-001 exists to fix, reached through a different
door. Reproduced by execution first (a chained
`sync_pair_from_dest`/`sync_pair_to_dest` test on scenario 2's fixture hit
the conflict), then fixed by requiring the boundary half to be able to back
the safety grant up: `dest_tip_represented_in_source` now also requires
either `newest_source_marker` to already find something branch-scoped on
the line, or that nothing between B1 and `dest_tip` carries a
self-verified `SourceToDest` marker at all. A dest ref parked purely on a
sibling's own mirror chain still refuses, with the operator's existing
recovery (delete the stray dest ref; decisions/0046's anchor resolution and
`branch_scoped_dest_tip` then give it a marker of its own) unchanged.
[Decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
records both the widening and this narrowing in its Consequences.

Full suite: 366 passed (363 before this step, plus three new tests — the
positive round-trip test, the branch-scoped negative unit test, and the
scenario-2 refusal regression test); `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets --all-features -- -D warnings`
clean; `cargo build --release --locked` succeeds.

## 2026-09-03 — code review of step 5's widening found a real safety-gate bug and a whole-run-abort bug, both fixed before commit

A code review of step 5's own widening (`anchor::dest_tip_represented_in_source`,
still uncommitted) found one blocking bug and one should-fix, both in the
same function, plus doc drift. Both are recorded in
[decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)'s
new 2026-09-03 addendum, which also relocates step 5's own rule description
out of `# Consequences` into that addendum, restated to describe the
corrected rule rather than the bug it replaces.

**CODE-001 (blocking):** the safety check's either/or — "`newest_source_marker(dest_tip,
branch)` finds something branch-scoped on the line" or "nothing on the line
carries a `SourceToDest` marker at all" — is unsafe. `newest_source_marker`
stops at the first branch-scoped match walking down from `dest_tip`, so a
*foreign*-branded marker sitting *above* the branch-scoped one it eventually
finds makes that scan return a stale, older boundary, while the
represented-prefix walk itself still grants representation because the
foreign marker is represented via case 1/case 2. The either/or then granted
safety on the stale boundary, and the branch replayed already-mirrored
content as new commits — CODE-001's own bug class through a new door.
Reproduced by execution (mirror `main` partway, mirror `release` further
along the same source line so its own marker lands above `main`'s on dest,
fast-forward dest `main` onto dest `release`'s tip, advance source `main` to
match, then sync `main` again): before the fix, the run silently granted
safety and reported the branch up to date with nothing pending, rather than
refusing.

Fixed by collapsing the either/or into one walk,
`newest_source_to_dest_marker_branch_between`: the newest self-verified
`SourceToDest` marker anywhere on dest's first-parent line from `dest_tip`
down to (and including) B1 — whichever branch's own scan would or wouldn't
find it — must be branded for the branch being processed, or there must be
no such marker in that range at all. `any_source_to_dest_marker_between` is
removed, replaced by this walk. New regression test
(`sync_pair_to_dest_refuses_when_a_foreign_branded_marker_sits_above_a_stale_branch_scoped_one`,
`tests::dest_to_source`) confirmed empirically to fail before the fix
(silently grants safety, no error) and pass after (refuses with today's
clean "isn't at a point this clone can safely build on" message).

**CODE-002 (should-fix):** `dest_to_source_boundary`'s own `bail!` for
decisions/0019's first-parent limitation (B1 confirmed a full-ancestry
descendant of `dest_tip`, but not reachable via first-parent alone —
already covered by the boundary walk's own tests in `marker_scan.rs`) was
left to propagate as `Err` through `dest_tip_represented_in_source`'s `?`.
For a configured branch this made no difference (`sync_pair_to_dest_with_key`
already bails the identical way on its own `?`), but for a *discovered*
branch it aborted the entire run instead of the per-branch halt
decisions/0046 Addendum 2 requires. Fixed with a bounded pre-check,
`b1_reachable_via_first_parent`, run before either walk that would
otherwise `bail!` on this shape, converting the refusal to `Ok(false)` — the
same per-branch shape every other "not accounted for" outcome in this
function already returns. New regression test
(`dest_resume_point_returns_none_instead_of_erroring_when_b1_is_off_the_first_parent_line`,
`tests::anchor`) confirmed empirically to fail before the fix (`Err`
propagates, naming decisions/0019's first-parent limitation) and pass after
(`Ok(None)`).

Doc drift also fixed: `anchor.rs`'s own doc comment on the disjunct CODE-001
replaced (which claimed it was "safe regardless of what else sits on it" —
exactly what CODE-001 disproved) and on the B1-precondition paragraph (which
claimed the first-parent-limitation `bail!` was deliberately left to
propagate as a hard error — exactly what CODE-002 fixed) are both rewritten
to describe the corrected behavior; `marker_scan.rs`'s cross-reference to
the old either/or wording is corrected too; and 0048's now-stale note that
`marker_scan.rs`'s implementation was still "current, uncommitted" (true
when written for step 4, false since d777a02) is deleted.

Full suite: 368 passed (366 before this round, plus the two new regression
tests), all three of step 5's own tests (the positive round-trip test, the
branch-scoped negative unit test, and the scenario-2 refusal regression
test) still passing under the corrected single-walk logic; `cargo fmt --all
-- --check` and `cargo clippy --workspace --all-targets --all-features -- -D
warnings` clean; `cargo build --release --locked` succeeds.

## 2026-09-03 — re-review of step 5's fix-up found the safety gate's range still didn't match the boundary scan's own range

A second code review of the previous entry's fix
(`anchor::newest_source_to_dest_marker_branch_between`), also before it was
ever committed, found one more real bug, with a verified one-line fix.

**CODE-001:** the walk searched only `dest_tip` down to (and including) B1 —
the same range [`dest_to_source_boundary`](../src/commands/sync/marker_scan.rs)
itself is bounded to. That range doesn't match what this check is actually
guarding: B1 is advanced by dest→source imports, which never consult this
source→dest-side safety gate at all, so the newest self-verified
`SourceToDest` marker genuinely on the line can sit *below* B1 once such an
import has moved past it. When that happens the B1-bounded search finds
nothing in range, reports "no marker at all", and grants safety on an empty
search — while [`newest_source_marker`](../src/commands/sync/marker_scan.rs)
(branch-scoped, unbounded, the actual boundary `dest_resume_point_for_branch`
resumes from next) walks straight past the foreign-branded marker below B1 to
a stale, older one further down that happens to be branded for this branch,
and the run replays already-mirrored content as a phantom conflict.
Reproduced by execution: extending
`sync_pair_to_dest_refuses_when_a_foreign_branded_marker_sits_above_a_stale_branch_scoped_one`'s
fixture with two more dest-native commits (so B1 lands above both existing
mirror markers), a real `sync_pair_from_dest` import of a dest-native edit to
already-mirrored content (`release.txt` — CODE-001's own headline symptom),
and a second import branded "sibling" per decisions/0048's own scenario-9
device, produced exactly this: a hard conflict on `release.txt` instead of
today's clean safety refusal.

Fixed by searching the *whole* of dest's first-parent line instead of
stopping at B1 — the same unbounded range `newest_source_marker` itself
walks, so the two can no longer disagree about what the newest marker on the
line is. Bounded only by `MAX_MARKER_SCAN_COMMITS`, same as every other scan
in this module. Widening the search cannot regress anything the B1-bounded
version already refused — it can only turn some wrongly-granted cases into
correct refusals. With `b1` no longer used for control flow, it drops as a
parameter of this function; `b1_reachable_via_first_parent`'s own doc comment
(CODE-002) is corrected to say it now protects only `dest_to_source_boundary`'s
walk, not this one. New regression test
(`sync_pair_to_dest_refuses_when_an_imported_dest_native_boundary_hides_a_foreign_mirror_beneath_it`,
`tests::dest_to_source`) confirmed empirically to fail before the fix (a real
conflict on `release.txt`) and pass after (today's clean "isn't at a point
this clone can safely build on" refusal).

Two doc-only findings from the same review, both recorded in
[decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)'s
addendum, no code change:

* **CODE-003:** `b1_reachable_via_first_parent`'s own scan-limit `bail!` is,
  in practice, a whole-run-abort path the addendum's "never a whole-run
  abort" framing doesn't quite cover — reachable only if dest's first-parent
  line exceeds 100,000 commits without ever reaching B1. Practically
  unreachable; now noted as an explicit exception.
* **CODE-004:** `dest_tip_represented_in_source` returns `Ok(false)`
  whenever `b1 == dest_tip` (`graph_descendant_of` is non-reflexive) —
  harmless today only because `dest_tip_accounted_for`'s case 3 already
  short-circuits before this function is ever called with that input. Now
  documented as a precondition on the function itself.

`anchor.rs`'s and `marker_scan.rs`'s doc comments describing the old
B1-bounded range are corrected to describe the whole first-parent line.
Decision 0048's addendum (its own "Decision" condition 2 and "Rejected
mid-flight" bullet, both of which described the range-bounded rule), its
front-matter description, and `design/decisions/index.md`'s 0048 entry are
all updated to match — the decision file gains a new "Corrected by a second
review, also before commit" section, distinct from the addendum's existing
"Rejected mid-flight, before either was committed" list, since this one was
found by a second review of the addendum, still before any of it was ever
committed.

Full suite: 369 passed (368 before this round, plus the one new regression
test), all five of step 5's own tests (the positive round-trip test, the
branch-scoped negative unit test, the scenario-2 refusal regression test,
the stale-branch-scoped-boundary regression test, and the whole-run-abort
regression test) still passing under the corrected whole-line logic;
`cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets
--all-features -- -D warnings` clean; `cargo build --release --locked`
succeeds.

## 2026-09-03 — CODE-001 closed

`docs/plans/2026-09-02/CODE-001-dest-to-source-boundary.md` is fully
implemented (steps 1-6). Original finding: a branch cut from a
round-tripped branch after `setup`, later added to `config.branches`,
inherited only the parent's `Setup` graft, so `pending_dest_commits` resumed
from dest's tip at setup time and replayed the parent's own already-mirrored
commits into a phantom conflict, with no supported recovery (`setup` refuses
to re-graft a branch carrying an inherited marker). [Decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
fixed the dest→source boundary itself (step 4: the represented-prefix walk,
after two more predicates were found insufficient and rejected before either
was committed) and then, by its own 2026-09-03 addendum (step 5), widened
source→dest's push-safety gate to agree with it (three more review-found
bugs — a stale-boundary disjunct, a whole-run-abort, and a range mismatch —
fixed before commit), so a
promoted branch now round-trips both directions in one run. Step 6 removes
the interim limitation notes this plan's step 1 put in `README.md` and
`design/requirements/0001-workflow-and-scope.md`, replacing them with the
now-supported path (add the branch, run `sync`; `setup` is not involved) and
a pointer to decisions/0048.

Full suite: 369 passed (unchanged from the previous entry — this step is
doc-only); `cargo fmt --all -- --check` and `cargo clippy --workspace
--all-targets --all-features -- -D warnings` clean; `cargo build --release
--locked` succeeds.

## 2026-09-04 — external review of the committed branch: the safety gate was on only one accounting path

An external review of the committed ARCH-001/CODE-001 branch found that the
newest-mirror-marker gate the two 2026-09-03 reviews above added and then
widened (`anchor::newest_source_to_dest_marker_branch_between`) ran only
inside `dest_tip_represented_in_source`, which
`dest_resume_point_for_branch` consults solely when
`dest_tip_is_accounted_for` has already returned false.

**CODE-001:** `dest_tip_accounted_for`'s case 3 — source's newest
`DestToSource` marker names `dest_tip` exactly — is satisfied by any ordinary
same-branch import, the most common way into the shape the gate guards. It
short-circuits the `||` before the gate is reached, and
[`newest_source_marker`](../src/commands/sync/marker_scan.rs) then walks past
the foreign-branded mirror to the stale branch-scoped one beneath it.
Reproduced by execution: the previous entry's fixture with n2 imported
*normally* for `main` (instead of via the "sibling"-branded scenario-9
device, which is the only reason that test ever reached the gate) produced
the identical phantom conflict on `release.txt`. Not a regression introduced
by this branch — the same bypass existed before the 0048 addendum — but the
addendum claimed to close exactly this symptom.

Fixed by moving the gate into its own function
(`anchor::newest_mirror_marker_belongs_to_branch`) that
`dest_resume_point_for_branch` applies after *either* accounting path accepts
`dest_tip`; `dest_tip_represented_in_source` now answers only the
represented-prefix question. Doc comments in `anchor.rs` and
[decisions/0048](decisions/0048-dest-to-source-resumes-from-the-newest-authenticated-boundary-on-either-side.md)
(new "Corrected by a third review, after commit" section) updated to match.
Regression test:
`sync_pair_to_dest_refuses_a_foreign_mirror_beneath_a_tip_accounted_for_by_an_ordinary_import`
(`tests::dest_to_source`), confirmed to fail before the fix and pass after.

Full suite: 370 passed (369 plus the new regression test); `cargo fmt --all
-- --check` and `cargo clippy --workspace --all-targets --all-features -- -D
warnings` clean; `cargo build --release --locked` succeeds.

## 2026-09-04 — DOC-001 closed: decisions/0046 Addendum 3 records Findings Q-S

`docs/plans/2026-09-02/DOC-001-record-f-a-f-b-f-c.md` is fully implemented.
Original finding: three behaviours of decisions/0046's implementation were
cited in code only by an ad hoc "F", hyphen, letter shorthand
(`mapping_index.rs`, `anchor.rs`, `mod.rs`, `git.rs`, and their tests), with
no matching entry in `design/` — and the shorthand collided with this
decision's own Addendum 1/2 finding letters, since those already number
their findings A–P.

[Decisions/0046](decisions/0046-dest-anchors-come-from-exact-authenticated-mappings.md)'s
new Addendum 3 gives the three behaviours their own names: provenance
surviving source-branch deletion (Finding Q — reconstruction lists dest's
branches directly and self-verifies an inherited marker against its own
recorded branch); a mapping whose canonical dest object is absent locally
halting that branch rather than being walked past to an older mapping
(Finding R); and self-exclusion of a branch's own sole projection during
canonicalization for its own rebuild, keeping it only when nothing else maps
the same source commit (Finding S) — under which CODE-004's accepted
trade-off (an own projection comparable with a sibling's is dropped even
when it would have been the common ancestor, safe under decisions/0038) is
now recorded. Every citing code comment across `src/git.rs`,
`src/commands/sync/{mapping_index,anchor,mod}.rs` and their tests is
updated from the old shorthand to `decisions/0046 Addendum 3, Finding
Q`/`Finding R`/`Finding S`; comment-only, no behaviour change.
`design/decisions/index.md`'s 0046 entry notes the addendum.

Full suite: 370 passed (unchanged — this work is doc/comment-only); `cargo
fmt --all -- --check` and `cargo clippy --workspace --all-targets
--all-features -- -D warnings` clean.

## 2026-09-04 — TEST-001 closed: the policy pin and pair key are enforced under test

`docs/plans/2026-09-02/TEST-001-pin-and-key-enforcement.md` is fully
implemented. Original finding: `marker::load_key` and
`policy::verify_expected_digest` forked on `#[cfg(test)]` to always succeed,
so `GITPRISM_STATE_KEY` and `GITPRISM_POLICY_SHA256`'s production branches
were dead code in every test build, and nothing asserted that a wrong or
missing value refuses before any fetch or ref mutation.

Both forks are removed. `marker::load_key_from_env`/
`policy::expected_digest_from_env` always read the real environment;
`marker::test_key()` and policy's `verify_digest` are the explicit test-only
and pin-comparison primitives, respectively. A new `SecretSource` trait
(`src/commands/mod.rs`) is read on demand — `state_key()`/
`expected_policy_digest()`, called at the exact point each command already
read the key/verified policy — so introducing it leaves each command's
observable error precedence unchanged: `sync`/`resolve` still read the key
before loading policy, `setup` still loads and verifies policy before reading
the key. One precedence detail did shift: the pin is now read from the
environment immediately before `policy::load`, rather than inside policy
verification after the control files are read, so with the pin unset *and*
the control files missing/unreadable, the error is now "pin must be set"
rather than the control-file error (see decisions/0026's addendum). `main.rs`
supplies `EnvSecrets`; tests supply `FixedSecrets`, built via
`FixedSecrets::for_fixture` in `src/testutil.rs`, which recomputes its
digest from the fixture's own files on every call rather than gathering it
once upfront. See [decisions/0026](decisions/0026-protected-versioned-policy.md)'s
new addendum.

Nine new refusal tests (three per command) prove an unset
`GITPRISM_STATE_KEY` or a wrong `GITPRISM_POLICY_SHA256` refuses before any
fetch or ref/tree mutation — no dest ref movement, no `FETCH_HEAD`, no
`OperationLock` file — and that correct values let the real env-reading path
run to completion. Three more prove today's per-command precedence
(`sync`/`resolve`: missing key reported before a missing config file;
`setup`: missing config file reported before a missing key). A new
`tests/cli.rs` exercises the actual compiled binary
(`env!("CARGO_BIN_EXE_gitprism")`): `--version`, a `sync` refusal with no
repository or env, and `policy-hash`'s output against a known-answer digest
shared by value with a new unit test in `src/policy.rs` (the crate has no
`[lib]` target, so the integration test can't call `digest_bytes` directly).

Landed as five commits rather than six: steps 2 (remove the forks) and 3
(introduce `SecretSource`) cannot each be independently green — step 2
alone leaves every existing fixture test failing at runtime with no
substitution mechanism yet, and step 3 alone breaks compilation of those
same call sites again until step 4's fixture migration — so they're one
commit together with step 4.

Full suite: 386 passed (383 unit + 3 `tests/cli.rs`, up from the 370
baseline plus these sixteen); `cargo fmt --all -- --check` and `cargo
clippy --workspace --all-targets --all-features -- -D warnings` clean;
`cargo build --release --locked` succeeds.

## 2026-09-04 — PERF-001 steps 1-3: measurement, a bounded-stdin runner variant, and decisions/0049

`docs/plans/2026-09-02/PERF-001-fetch-dest-heads-once.md`: reconstruction
and dest→source each open one transport per dest branch (up to
`MAX_SOURCE_BRANCHES` times), so a dest with a few hundred branches makes
even a no-op sync slow. Step 1 adds a `#[cfg(test)]` thread-local subprocess
counter in `src/git.rs` and a baseline test: a no-op sync with dest carrying
12 branches (2 configured) spawns 20 git subprocesses today.

Step 2 adds [decisions/0031](decisions/0031-centralized-git-process-runner.md)'s
Addendum 2026-09-04 (a runner variant, `run_git_stdin_output`, may pipe
caller-generated bounded input from a helper thread instead of a null
stdin — decision 0031's null-stdin rule is about not inheriting an
interactive stdin, not about a caller supplying its own already-bounded
data) and implements it, sharing one spawn/capture core with the existing
runner.

Step 3 decides [decisions/0049](decisions/0049-dest-heads-are-fetched-once-into-a-transient-namespace.md):
one `git fetch -q --stdin` at the start of `run`, built from the existing
bounded `ls-remote` listing, lands every listed dest head under a transient
`refs/gitprism/fetched/dest/*` namespace (cleared before every fetch) that
reconstruction and dest→source then read via git2 instead of fetching per
branch; source→dest's own per-branch lease fetch (decisions/0040) is
unchanged. Amends decisions/0046 Addendum 2, Finding K and decisions/0041;
explicitly does not touch decisions/0046's "no dedicated `refs/gitprism/*`
mapping refs" constraint, which is about durable mapping state, not this
transient per-run cache.

Steps 4-7 (the `fetch_heads_into_namespace` implementation, reconstruction
and dest→source reading the namespace, and tightening the measurement) are
tracked in the same plan file.

## 2026-09-04 — PERF-001 steps 4-7: fetch_heads_into_namespace, reconstruction and dest→source wired to the namespace, measurement tightened

Step 4 adds `git::fetch_heads_into_namespace` next to `fetch`: every
existing `refs/gitprism/fetched/dest/*` ref is cleared through git2 first
(failing above `MAX_SOURCE_BRANCHES` pre-existing refs), then every listed
branch is fetched from `url` in one `git fetch -q --stdin` transport onto
`refs/gitprism/fetched/dest/<name>` using the step-2 runner variant. Tests
(two bare/local repos) cover: every listed branch lands under the namespace
and an unlisted one doesn't; a branch deleted on dest between the listing
and the fetch fails the whole fetch with git's own "couldn't find remote
ref" and leaves no namespace ref behind; an unusual-but-valid branch name
(`a/b.c-d`) round-trips; a stale ref from a previous run's namespace is
removed by the clear-before-fetch step.

Step 5 switches `reconstruct_mapping_index` to call
`fetch_heads_into_namespace` once for the whole dest listing instead of
fetching each advertised dest head individually, reading tips back through
the new `dest_head_from_namespace`; `fetch_dest_head_for_reconstruction` and
its per-branch list/fetch race recovery (decisions/0046 Addendum 2 Finding
G) are deleted. Because the bulk fetch is all-or-nothing, a name listed but
deleted before the fetch now surfaces as a whole-fetch error before any
mutation instead of being individually recovered as absent — decisions/0049's
accepted trade-off. The Finding G tests are adapted accordingly; Finding J
and 0047's own per-branch-refusal test are unaffected.

Step 6 moves the dest branch listing and its bulk namespace fetch into
`run`, once, before dest→source, sharing both with reconstruction and with
`sync_pair_from_dest_with_key`. The latter replaces its `remote_ref_exists`
+ `fetch` pair with: existence from the listing when it
`can_establish_absence()` (else one `remote_ref_exists` call), tip from the
dest namespace ref, falling back to an individual fetch only for a branch
beyond the branch-limit horizon that the bulk fetch never covered. The
exact "has no ref on dest anymore" error message is unchanged, and the
push-race retry loop (which refetches source, not dest) is untouched.

Step 7 finalizes the step-1 counter test (tightened incrementally across
steps 5-6: 20 → 9 → 5 git subprocesses for the 12-branch/2-configured
no-op case: one listing, one bulk fetch, one git-version check, one lease
fetch per source branch) and adds the plan's second counter test — the
same shape with 300 dest branches (2 configured, 298 dest-only, cheap
empty-tree commits) — asserting the identical constant 5, proving the
subprocess count no longer scales with dest's branch count at all.

Full suite: 398 passed (395 unit + 3 `tests/cli.rs`); `cargo fmt --all --
--check` and `cargo clippy --workspace --all-targets --all-features -- -D
warnings` clean; `cargo build --release --locked` succeeds. PERF-001 is
implemented in full except step 8 (a run-wide deadline), which the plan
scopes out as a separate, optional follow-up.


## 2026-09-07 — reconcile the 2026-09-02 review and plan statuses

Checked the review backlog against `f1794e5`. Added a dated status update to
`docs/2026-09-02_REPOSITORY_REVIEW.md` and a completion table to its plan index;
marked CODE-002, DOC-001, and TEST-001 implemented, CODE-004's documentation
step complete, and TEST-GAPS partially complete. Corrected PERF-002's reference
to superseded branch-additive exclusions and TEST-001's blanket claim of
unchanged error precedence. No architecture or code changes.

`cargo test --workspace --all-features` passed 400 tests (397 unit + 3 binary
integration), zero failures, during the status review. Other release gates
were not rerun for this documentation update.

## 2026-09-07 — incorporate production-readiness follow-up

Added CODE-010 (stale source with newer objects present can force dest backwards)
and CODE-011 (generated marker messages exceed the reader's limit) to the
September 2 review as a dated follow-up. These preserve the identities of the
completed CODE-001/002 tasks. Both were reproduced through the compiled CLI
during the review at `f1794e5`; no implementation changes made.

Added proposed plans and a remaining-work queue, retaining completed, accepted
and withdrawn statuses. CODE-010 requires owner discussion and a recorded
authorization decision before implementation. CODE-011 includes existing-state
recovery assessment. Corrected TEST-GAPS expectations for locally committed
resolutions after rejected pushes and synthetic versus real merge picks; made
its module split optional. CODE-004's optional optimization follows CODE-010.

Review evidence: 400 tests passed on Rust 1.98 and 1.89, checks passed on both,
formatting and Clippy passed on 1.98. This documentation-only incorporation
checks local Markdown links and diff whitespace; it does not rerun Rust tests.

## 2026-09-07 — decide CODE-010 and CODE-011 scope

CODE-010 was first drafted as decision 0050 "ambiguous source rewrites
require operator reconciliation": halt every non-descendant mirror-only case
and route rewrites to a revert-based operator playbook. Reviewing that draft
against the bundle showed it contradicted requirements/0001 step 3 (as
amended in `cdac783`), decisions 0038 and 0039 — all of which grant
mirror-only force on a deliberate source rewrite — left 0040's lease with
nothing to guard, and turned every routine feature-branch rebase into a
permanent per-branch halt. The owner reaffirmed source authority for
mirror-only branches; the draft was withdrawn before commit.

Decision 0050 as accepted, "mirror-only force requires the local tip to
match the source remote's tip", locates the defect in *which tip is trusted*:
0039's condition 4 compares this clone's local branch against the boundary,
and only the source remote can tell a behind checkout from a real rewrite. A
fifth condition is added — `source_tip` must equal the OID `git ls-remote`
reports for `refs/heads/<branch>` on decisions/0013's source URL, queried in
the same push attempt and re-queried on each 0040 retry. Mismatch, missing
branch or query failure is decisions/0045's per-branch halt; the fast-forward
path is untouched. 0039 carries an amendment banner; 0038, 0040 and the
requirement are unchanged. Playbook 0003 covers the stale-checkout recovery
(`merge --ff-only`, push or drop local-only commits, fix the query) and was
executed against a local bare remote. Plan CODE-010 rewritten around the
five-condition rule with the regression list 0050 requires.

The 0032 addendum records CODE-011 as prevention plus existing-state
limitation documentation, with no repair or migration requirement.

Updated review and plan statuses; both implementations remain pending.
Documentation only; local links checked.

## 2026-09-07 — implement CODE-010 (decision 0050's fifth condition)

Added `git::remote_branch_tip`, a sibling of `remote_ref_exists` that returns
the OID a URL advertises for `refs/heads/<branch>` via `git ls-remote
--exit-code`. Its parser trusts only the output line whose refname field is
an *exact* match for the query — `ls-remote` matches refnames at the tail on
a slash boundary, so a decoy ref (e.g. `refs/heads/a/refs/heads/task`) can
share a query with the real branch and would otherwise be able to supply the
OID condition 5 compares against. Caught by review (see below) before
landing, not by the first draft.

Wired condition 5 into `sync_pair_to_dest_with_key`'s `ForceMirrorOnly` arm
in `sync/mod.rs`: once `mirror_only_rewrite_detected` holds, the source
remote's advertised tip for the branch is queried fresh on every retry
attempt (never cached across attempts or branches) and compared to the
local tip. Equal proceeds exactly as before. Any mismatch, missing branch,
or query failure is decisions/0045's per-branch halt (`Outcome::Error`,
`Ok(true)`), with a new message naming the branch, local tip, source-remote
state, prior boundary and playbook 0003 — `unsafe_to_build_on_message` is
not reused, this halt has a different cause. The fast-forward and
round-tripped paths are unchanged; condition 5 is unreachable from them.

Regression-first per AGENTS.md: extended the F-01 stale-clone fixture in
`sync/tests/anchor.rs` for the fetch-without-pull shape and added a
`tests/cli.rs` fixture with real bare source/dest remotes, both confirmed
failing against `f1794e5` before the fix (verified independently in review
by reverting the three changed source files and rerunning). Added coverage
for local-ahead-of-source, branch-deleted-on-source, unreachable-source-URL,
per-branch isolation, and the `merge --ff-only` recovery/no-op-rerun path.
Existing genuine-reset/rebase/amend/round-tripped fixtures needed their
placeholder `"unused"` source URLs replaced with a real self-pointing URL,
since condition 5 now actually queries it; their original expectations are
unchanged (confirmed by the same revert-and-rerun check).

Code review (code-reviewer agent) returned APPROVE WITH CHANGES: the
tail-matching decoy-ref gap above (CODE-001, MEDIUM — the one check the
whole change rests on), a missing assertion that the halt names both tips
and omits "source branch was rewritten" (TEST-002), an unbounded
malformed-OID diagnostic inconsistent with the rest of `git.rs`'s
`git_diagnostic` framing (CODE-003), and a doc comment overstating SHA-256
support (INFO-004). All four fixed: the parser now requires an exact
refname match with a regression test reproducing the decoy-line output
against a real bare remote; `tests/cli.rs` asserts both tips appear and the
rewrite line does not; the malformed-OID field is now routed through
`git_diagnostic`; the doc comment corrected. INFO-005 (self-remote fixtures
substitute for a literal third-remote fixture) and INFO-006 (diagnostic-only
error swallow in `boundary_for_halt`) were left as informational, no code
change.

`cargo test --workspace --all-features --locked`: 412 tests passed (408
unit + 4 `tests/cli.rs`), zero failures. `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets --all-features --locked -- -D
warnings` clean. CODE-010 is implemented; decision 0050 and playbook 0003 no
longer describe pending work.

## 2026-09-24 — playbook 0001: stale local branches on a reused GitLab checkout

A branch deleted on source kept syncing from a shell-executor runner using
`GIT_STRATEGY: fetch`: the job's `git branch -f "$CI_COMMIT_BRANCH" HEAD`
left a local branch behind that GitLab's fetch never prunes, and gitprism
discovers branches from local `refs/heads/*` (decisions/0017). Added the
"Deleted source branches keep syncing" known problem to playbook 0001,
recommending `git checkout --detach` plus
`git fetch --prune origin '+refs/heads/*:refs/heads/*'` before `sync`, and
replaced the policy section's `git branch -f` advice with a pointer to it.
Confirmed working on the affected runner. No tool change.

## 2026-10-08 — decision 0051: first-parent scans follow parent links directly

Pre-upgrade review of v0.1.7 → `50bdcc3` found a no-op sync of 46 branches
over 11.5k commits taking 51 s (v0.1.7: ~3.5 s). Cause: libgit2 pre-walks the
whole reachable history before a sorted `Revwalk` yields anything, and
decisions/0046's scheduling runs a distance walk per remaining branch per
round. Decided [decisions/0051](decisions/0051-first-parent-scans-follow-parent-links-directly.md):
`marker_scan::first_parent_chain` (a `parent_id(0)` iterator that loads a
commit only when the next one is asked for) replaces the sorted revwalk in
`mapping_index` (reconstruction, distance lookup) and `marker_scan`'s three
scans. `pending_dest_commits`' three callers drop the "rewritten outside
gitprism?" context. The ~100k complete-scan ceiling is recorded and added
to requirements/0001's open questions. After the change: 51 s → 2.2 s
(11.5k/46 branches), 205 s → 2.3 s (99k/31 branches). Tests first: seven new
(scans don't read below where they stop; missing inspected commits still
fail, including a mapped commit that is itself missing; reconstruction
truncates at its horizon before loading a missing commit beyond it — the
last two from Jack's review), one strengthened. Full suite 415 + 4 passing; fmt and clippy clean.
v0.1.7 → this build upgrade fixture re-run: clean. Design reviewed by Jack.

## 2026-10-13 — decision 0052: lockstep branches reuse an existing projection

v0.1.9 bug: `develop` and `feat/x` advancing together
each replayed the shared commits onto their own dest tip, producing
identical-tree, incomparable copies; a branch created from a shared commit then
halted with `contradictory dest mappings`. Recovery by force-moving the
configured `feat/x` onto develop's projection aborted the whole run. Decided
[decisions/0052](decisions/0052-lockstep-branches-reuse-an-existing-projection.md),
designed and reviewed with Jack:
- An existing-ref branch reuses another branch's exact projection, by
  fast-forward or a two-parent bridge with its own tip first, once a bounded
  lineage proof passes, and halts when the proof fails.
- The foreign-marker refusal becomes a per-branch halt for configured branches
  too, amending 0045.
- `resolve` checks the same rule at start and again before pushing.

Three implementation-time amendments were reviewed by Jack:
- in-range imports count as represented lineage (single-parent only);
- Step 1 scans every pending mapping, not just the newest;
- commits replay loop-prevents never trigger reuse.

The operator accepted the halts for a feature branch fast-forwarded onto
another branch's history, the candidate-bridge restriction, and the
truncated-index gap. Copybara was checked as prior art. It resumes per
destination ref from its own label and has no cross-branch reuse; its
`FAKE_MERGE` is the closest precedent for the bridge's shape. Before the change,
the six observed-scenario and bug-2 tests failed for the reported reasons. Four
existing foreign-marker tests changed from whole-run error to per-branch halt.
Not test-first, written after the implementation:
- proof budget, bridge trust, alias order, prefix naming, policy-before-reuse,
  truncated index, classification horizon (injected limit), import proofs,
  Step 1 scan;
- `resolve` start/finish (including finish refusing a `Contradictory`
  mapping) and conflict continuation after a bridge or a fast-forward alias;
- fresh-clone reconstruction, configured round-trip after a bridge.
Mutation checks confirm that the loop-prevention seam test, `resolve`'s
start/finish refusal tests and the fast-forward alias test fail without the
code they cover. That doesn't make
them test-first.
Jack approved the decision and implementation on 2026-10-13. His sequential,
independent verification on the final files: `cargo test --workspace
--all-features --locked` 441 unit + 4 CLI pass, and fmt, clippy `-D warnings`
and `git diff --check` pass. Earlier failures in his run (`subprocess_runner`,
umask) didn't reproduce; overlapping builds are a plausible explanation, not a
proven cause. Still accepted as limitations:
- the normal-workflow halts;
- the candidate two-parent restriction;
- the incomplete-index gap;
- the cross-branch concurrency boundary.

## 2026-10-13 — decision 0053 (draft): configured dest ref recreation is an explicit opt-in

v0.1.9 deadlock: a configured
branch whose dest ref carried another branch's marker or was deleted could
only be recovered by unconfiguring it for one run (two policy commits, two pin
updates). Drafted
[decisions/0053](decisions/0053-configured-branch-dest-ref-recreation-is-an-explicit-opt-in.md):
an absent configured dest ref halts that branch only; `sync --recreate-dest
<branch>` recreates it through the existing decisions/0046 + 0044 path with a
create-only push lease.
Amends decisions/0018 Case 1 and decisions/0052 Part 2's remedy text.
Automatic adoption of a foreign-marker tip stays out of scope. Jack's first
review: create-only lease instead of a resume fallback, removal before
scheduling, no fallback below a missing anchor object, honest scope wording,
more tests. Second review: Git reports a ref already equal to the proposed
tip as up to date, not a lease rejection (checked in a fixture by Jack), so
`CreateOnly` treats porcelain `=` as an appearance halt; import of extra anchor
history is considered, not guaranteed. Revised; Jack approved the design; the
operator approved it and it is `stable`.

Implemented test-first. New tests: `sync/tests/recreate.rs` (13), five
`git::tests` create-only push tests, one CLI parse test. Updated: the two
decisions/0018 Case 1 tests now expect the per-branch halt. Before the
implementation, against signature-only stubs, 14 failed. The rest already
passed: CLI parsing and deduplication (plain data); create-only pushes of an
absent ref and over an incompatible ref (git refuses the latter either way);
and the incompatible-concurrent-ref, no-anchor and missing-object sync tests,
whose expected failure the old resume refusal or whole-run bail produced. Their
halt reasons were checked in the per-branch output after the implementation. `README.md` documents the flag. Jack's implementation
review (CODE-0053-01): a recreation whose first replayed commit conflicted
pushed a marker naming `source_tip`, certifying the conflicted commit as
synced. 0053 now states decisions/0052 Step 7's invariant for this path. The
shared `!dest_ref_exists`/rebuild fallback names the resume boundary when a
conflict precedes any built commit, which also covers a discovered branch's
first sync and a mirror-only rebuild. Two resolve tests use decisions/0052's
`q` shape: conflict on the first commit (failed before the fix, naming the
conflicted commit) and after a clean prefix (already passed; built commits
keep their counterparts). Both resolve and continue. CODE-0053-02: both new
remedies put the raw branch name in a suggested shell command; they now show
`{branch:?}` outside a `gitprism sync --recreate-dest <branch>` placeholder
(resolve's existing convention). The usage errors name the value as
`--recreate-dest` value `"<name>"`, not as a command. A hostile valid ref
test (`feature-$(touch-pwned)`) failed before the change. Jack approved the
implementation with no remaining findings after independent sequential checks
on the final files: `cargo test --workspace --all-features --locked` (463 unit
+ 4 CLI), `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --all-features --locked -- -D warnings` and `git diff --check`
all pass.

## 2026-10-30 — SEC-001: dependency advisories and release gate

[RUSTSEC-2026-0385](https://rustsec.org/advisories/RUSTSEC-2026-0385.html)
(`ctutils` < 0.4.4, via `digest` ← `hmac`/`sha2`) affected v0.1.9–v0.1.11.
[RUSTSEC-2026-0418](https://rustsec.org/advisories/RUSTSEC-2026-0418.html)
(`libz-sys` ≤ 1.1.30, via `libgit2-sys` ← `git2`) affected v0.1.0–v0.1.11.
Fixed by `ctutils` 0.4.7 (#31) and `libz-sys` 1.1.31 (#32), released in
v0.1.12; release notes of v0.1.0–v0.1.11 point to it. Tags and artifacts are
unchanged.

`ctutils`: marker authentication uses `HmacSha256::verify_slice`
(decision 0025). Source inspection does not show that path reaching the
advisory's affected operations, and no usable side channel has been
demonstrated; no key rotation or mapping-history change. `libz-sys`: the
environment leak requires `cc` ≥ 1.6.0; every release locked `cc` 1.4.2 and
CI does not cache `target/`.

v0.1.11 was tagged while CI on `main` was failing the audit. `release.yml` now
runs the reusable `dependency-policy.yml` (RustSec audit and cargo-deny) on the
tagged commit and `publish` depends on it (#33); a dispatched release of
v0.1.11 failed the gate and skipped `publish`. Playbook 0002 "Publication"
updated. Decision 0025 unchanged. Plan:
`docs/plans/2026-10-29/SEC-001-ctutils-rustsec-2026-0385.md`.

## 2026-12-02 — SEC-002: libz-sys RUSTSEC-2026-0544

[RUSTSEC-2026-0544](https://rustsec.org/advisories/RUSTSEC-2026-0544.html)
(`libz-sys` 1.1.25–1.1.32, via `libgit2-sys` ← `git2`; heap overflow in
zlib's `gzprintf`/`gzvprintf` after a stalled non-blocking `gzwrite`) failed
the dependency audit on `main`. The lockfiles of v0.1.0–v0.1.14 pinned an
affected `libz-sys` version. Fixed by `libz-sys` 1.1.33. No `gz*` file API
call was found in libgit2 1.9.6's sources, the `git2` bindings or gitprism, so
no known path reaches the overflow. Tags and
artifacts are unchanged.

Same change: `rustix` 1.1.6
([RUSTSEC-2026-0486](https://rustsec.org/advisories/RUSTSEC-2026-0486.html),
unsound xattr functions; dev-only via `tempfile`) and `pin-project-lite`
0.2.19 (0.2.17 was yanked).

## 2026-12-02 — decision 0054: mirror-only work can be scoped per run

Recorded [decisions/0054](decisions/0054-mirror-only-work-can-be-scoped-per-run.md)
and implemented it. `sync` gains `--mirror <BRANCH>` (repeatable) and
`--no-mirror` (`SyncOptions::mirror_scope`). Only the source→dest work list is
filtered (`source_to_dest_work`); the mapping index still receives every source
branch. Playbooks/0001 gains job commands; README documents the flags.

Tests in `src/commands/sync/tests/scope.rs` and `src/cli.rs`, written first;
all but Test 6 failed before the change. Test 6 (scoped child anchors on an
out-of-scope parent's mapping) already passed and guards the index input.
Test 7a: `--mirror child` replays the shared commit itself; the later
`--mirror parent` gets a 0044 alias on the child's projection. Test 7b,
derived from decisions/0052 before writing it: the existing parent's tip is
its own content-changing projection, so `A = {T}`, `G = T` and the lineage is
the child's projection of the pending commit; the parent fast-forwards to an
alias on it naming that commit. Observed as derived.

Verification: `cargo test --workspace --all-features --locked` (477 unit + 4
CLI), `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
--all-features --locked -- -D warnings` and `git diff --check` all pass.

## 2026-12-29 — SEC-003: git2 0.22 for RUSTSEC-2026-0706

[RUSTSEC-2026-0706](https://rustsec.org/advisories/RUSTSEC-2026-0706.html)
(`git2` < 0.22.0, undefined behavior in `DiffBinaryFile::data()`) failed the
dependency policy. gitprism does not use `DiffBinaryFile`. Fixed by `git2`
0.22.0, which moves the bundled libgit2 from 1.9.6 to 2.0.0. Two libgit2 2.0
changes needed a guard to keep existing behavior:

* Status refreshes the index by default. A refused `sync` preflight turned an
  empty intent-to-add file into a staged one. Both status calls in
  `sync/local_advance.rs` set `update_index(false)`.
* SHA-256 repositories open successfully; with libgit2 1.9 discovery rejected
  them. Marker trailers and git output are parsed as SHA-1 object IDs, so
  `setup` could write a graft that `sync` cannot read. `setup`, `sync` and
  `resolve` check the object format right after discovery and refuse anything
  but SHA-1. SHA-256 support remains out of scope.

Each guard has regression tests that fail without it.
