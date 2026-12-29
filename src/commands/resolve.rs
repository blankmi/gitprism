//! `gitprism resolve` — see design/decisions/0007-conflict-policy-hard-stop.md,
//! design/decisions/0008-ship-resolve-helper.md, and
//! design/decisions/0015-resolve-real-git-cherry-pick-explicit-continue.md.
//!
//! Two invocations, matching git's own `rebase`/`cherry-pick`/`merge
//! --continue` convention rather than one command guessing which case it is:
//!
//! - `gitprism resolve <branch>` — identifies the oldest still-pending dest
//!   commit for `branch` (recomputing exactly what `sync` would build next,
//!   see `commands::sync::pending_dest_commits`) and drives a real `git
//!   cherry-pick` subprocess against it. Clean: gitprism finishes it
//!   immediately, no human needed. Conflict: real conflict markers are left
//!   in the working tree for the human to resolve with ordinary git.
//! - `gitprism resolve <branch> --continue` — finishes a cherry-pick already
//!   started above, once the human has resolved its conflicts and `git
//!   add`ed them.
//!
//! With `--direction source-to-dest`, the same surface starts an authenticated
//! filtered patch in an isolated linked worktree and `--continue` finalizes its
//! staged index without changing the source checkout (decision 0027).
//!
//! Either way, "finishing" never trusts git's own auto-committed result: it
//! rebuilds the commit via `commands::sync::build_source_commit`, the exact
//! function `sync` itself uses, so a human's hands touching one commit never
//! produces a different shape than gitprism's own automatic ones
//! (decisions/0003, 0010) — then pushes it to source, ff-only
//! (decisions/0009).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use git2::{Oid, Repository, Signature};

use crate::commands::SecretSource;
use crate::commands::sync::anchor::{ResumeRefusal, dest_resume_point_for_branch};
use crate::commands::sync::filter::filter_tree;
use crate::commands::sync::policy_check::{
    find_control_file_policy_mismatch, policy_mismatch_message,
};
use crate::commands::sync::{
    build_dest_commit, build_pending_dest_tip, build_source_commit, foreign_mirror_marker_message,
    pending_commits, pending_dest_commits, resolve_finish_reuse_refusal,
    resolve_start_reuse_refusal,
};
use crate::config::Config;
use crate::exclude;
use crate::git::{self, CherryPickOutcome, PushMode};
use crate::limits;
use crate::marker;
use crate::policy;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    DestToSource,
    SourceToDest,
}

fn read_state_file(path: &Path, description: &str) -> Result<String> {
    let bytes = limits::read_regular_file(path, limits::MAX_STATE_FILE_BYTES, description)?;
    std::str::from_utf8(&bytes)
        .with_context(|| format!("{description} at {} is not valid UTF-8", path.display()))
        .map(str::to_owned)
}

/// Builds this fixture's own secrets from its control files (see
/// `commands::FixedSecrets`), resolving a relative `config_path` against
/// `cwd` the same way `run_with_direction` resolves it below, so a fixture
/// hashes the same file `run_with_direction` actually reads.
#[cfg(test)]
fn fixture_secrets(cwd: &Path, config_path: &Path) -> crate::commands::FixedSecrets {
    // Resolved the same way `run_with_direction` resolves it below:
    // against the discovered repo's `workdir()`, not raw `cwd` — these
    // differ once `cwd` is a subdirectory of the repository rather than
    // its root (TEST-001 review fix). Falls back to `cwd` itself when
    // discovery fails (no repo there, or a bare one), so a genuinely
    // broken `cwd` still reaches `run_with_direction`'s own error instead
    // of a different one raised here.
    let source_root = Repository::discover(cwd)
        .ok()
        .and_then(|repo| repo.workdir().map(Path::to_path_buf))
        .unwrap_or_else(|| cwd.to_path_buf());
    let resolved_config_path = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        source_root.join(config_path)
    };
    crate::commands::FixedSecrets::for_fixture(
        &resolved_config_path,
        &source_root.join(exclude::FILENAME),
    )
}

/// Test-only convenience: dest-to-source with this fixture's own secrets,
/// so existing fixture tests keep calling `run(cwd, config_path, branch,
/// continue)` unchanged.
#[cfg(test)]
pub(crate) fn run(cwd: &Path, config_path: &Path, branch: &str, r#continue: bool) -> Result<()> {
    let secrets = fixture_secrets(cwd, config_path);
    run_with_direction(
        cwd,
        config_path,
        branch,
        r#continue,
        Direction::DestToSource,
        &secrets,
    )
}

/// Test-only convenience for the `--direction source-to-dest` fixtures:
/// same idea as [`run`], parameterized by direction.
#[cfg(test)]
fn run_with_direction_test(
    cwd: &Path,
    config_path: &Path,
    branch: &str,
    r#continue: bool,
    direction: Direction,
) -> Result<()> {
    let secrets = fixture_secrets(cwd, config_path);
    run_with_direction(cwd, config_path, branch, r#continue, direction, &secrets)
}

pub fn run_with_direction(
    cwd: &Path,
    config_path: &Path,
    branch: &str,
    r#continue: bool,
    direction: Direction,
    secrets: &dyn SecretSource,
) -> Result<()> {
    // Repository discovery first, so a wrong cwd reports that, not a
    // missing/malformed state key (F-14) — both are validated before
    // fetching or changing the working tree either way.
    let repo = Repository::discover(cwd).with_context(|| {
        format!(
            "gitprism resolve must be run inside an existing git repository (none found at or above {}) — has `gitprism setup` been run?",
            cwd.display()
        )
    })?;
    crate::commands::ensure_sha1_object_format(&repo)?;
    let state_key = secrets.state_key()?;
    let source_root = repo
        .workdir()
        .context("gitprism resolve requires a repo with a working tree, not a bare repo")?
        .to_path_buf();

    let config_path = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        source_root.join(config_path)
    };
    let expected_digest = secrets.expected_policy_digest()?;
    let verified_policy = policy::load(
        &config_path,
        &source_root.join(exclude::FILENAME),
        &expected_digest,
    )?;
    let config = verified_policy.config;
    let config_raw = verified_policy.config_raw;
    let ignore_raw = verified_policy.ignore_raw;
    let exclude_list = verified_policy.exclude_list;
    git::validate_branch_name(branch)
        .with_context(|| format!("validating requested branch {branch:?}"))?;

    let branch = match direction {
        Direction::DestToSource => config
            .branches
            .iter()
            .find(|b| b.as_str() == branch)
            .with_context(|| {
                format!("gitprism resolve {branch}: no configured branch {branch:?}")
            })?,
        Direction::SourceToDest => {
            repo.find_branch(branch, git2::BranchType::Local)
                .with_context(|| {
                    format!("gitprism resolve {branch}: no local source branch {branch:?}")
                })?;
            branch
        }
    };

    let _operation_lock = crate::lock::OperationLock::acquire(&repo)?;

    let cherry_pick_head = repo.path().join("CHERRY_PICK_HEAD");

    match direction {
        Direction::DestToSource => {
            if r#continue {
                resolve_continue(
                    &repo,
                    &source_root,
                    &config,
                    branch,
                    &cherry_pick_head,
                    &state_key,
                )
            } else {
                resolve_start(
                    &repo,
                    &source_root,
                    &config,
                    branch,
                    &cherry_pick_head,
                    &state_key,
                )
            }
        }
        Direction::SourceToDest => resolve_source_to_dest(
            &repo,
            &source_root,
            &config,
            branch,
            r#continue,
            &state_key,
            &exclude_list,
            &ignore_raw,
            &policy::digest_bytes(config_raw.as_bytes(), ignore_raw.as_bytes()),
        ),
    }
}

/// Verifies `branch` is the one actually checked out — both `resolve_start`
/// (cherry-pick operates on the working tree, so the wrong branch checked
/// out would silently pick onto the wrong history) and `resolve_continue`
/// (finishing needs to read/move the same branch) depend on this.
fn require_branch_checked_out(repo: &Repository, branch: &str) -> Result<()> {
    let refname = format!("refs/heads/{branch}");
    let head = match repo.head() {
        Ok(head) => head,
        Err(_) => {
            anyhow::bail!(
                "gitprism resolve: branch {branch:?} isn't checked out — check it out first with `git checkout <branch>`"
            );
        }
    };
    let head_name = std::str::from_utf8(head.name_bytes()).with_context(|| {
        format!(
            "HEAD names a non-UTF-8 ref {}; gitprism cannot safely select the checked-out branch",
            git::escape_bytes(head.name_bytes())
        )
    })?;
    let head_points_here = head_name == refname;

    if !head_points_here {
        anyhow::bail!(
            "gitprism resolve: branch {branch:?} isn't checked out — check it out first with `git checkout <branch>`"
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Source-to-dest resolution (decision 0027)
// ---------------------------------------------------------------------------

struct SourceToDestOperation {
    worktree: PathBuf,
    worktree_repo: Repository,
    state_commit: Oid,
    cherry_pick: Oid,
    source_commit: Oid,
    checkout_base: Oid,
    refname: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SourceToDestFinishMode {
    Immediate,
    Continue,
}

/// Resolve source→dest in a linked worktree. The source checkout remains
/// untouched while the operator edits the filtered destination-space tree.
#[allow(clippy::too_many_arguments)]
fn resolve_source_to_dest(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    r#continue: bool,
    state_key: &marker::StateKey,
    exclude_list: &exclude::ExcludeList,
    ignore_raw: &str,
    policy_digest: &str,
) -> Result<()> {
    require_branch_checked_out(repo, branch)?;
    if r#continue {
        let operation = find_source_to_dest_operation(repo, branch, state_key)?;
        finish_source_to_dest(
            repo,
            source_root,
            config,
            branch,
            operation,
            state_key,
            exclude_list,
            ignore_raw,
            policy_digest,
            SourceToDestFinishMode::Continue,
        )
    } else {
        if find_source_to_dest_operation(repo, branch, state_key).is_ok() {
            anyhow::bail!(
                "gitprism resolve: a source-to-dest resolution is already in progress for {branch:?} — resolve it in the reported worktree and run `gitprism resolve <branch> --direction source-to-dest --continue`, or remove it with `git worktree remove --force <path>`"
            );
        }
        start_source_to_dest(
            repo,
            source_root,
            config,
            branch,
            state_key,
            exclude_list,
            ignore_raw,
            policy_digest,
        )
    }
}

/// Deletes `refname` (the resolve state ref [`start_source_to_dest`] just
/// created) as part of cleaning up after a failed start — named and
/// separated out, rather than an inline closure, so a real deletion failure
/// (e.g. an unwritable refs directory) is independently testable (F-12).
fn delete_resolve_state_ref(repo: &Repository, refname: &str) -> Result<()> {
    repo.find_reference(refname)
        .and_then(|mut reference| reference.delete())
        .with_context(|| format!("deleting resolve state ref {refname:?} during cleanup"))
}

#[allow(clippy::too_many_arguments)]
fn start_source_to_dest(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    state_key: &marker::StateKey,
    exclude_list: &exclude::ExcludeList,
    ignore_raw: &str,
    policy_digest: &str,
) -> Result<()> {
    let source_tip = repo
        .find_branch(branch, git2::BranchType::Local)
        .with_context(|| format!("resolving source branch {branch:?}"))?
        .get()
        .peel_to_commit()
        .with_context(|| format!("resolving source branch {branch:?} to a commit"))?
        .id();
    let dest_url = config.dest_url()?;
    if !git::remote_ref_exists(source_root, &dest_url, branch)? {
        anyhow::bail!(
            "gitprism resolve: source-to-dest has no destination ref for mirror-only branch {branch:?}; run sync to create its first destination branch"
        );
    }
    git::fetch(source_root, &dest_url, branch)
        .with_context(|| format!("fetching dest branch {branch:?} from configured remote"))?;
    let dest_tip = repo
        .find_reference("FETCH_HEAD")
        .context("reading FETCH_HEAD after fetch")?
        .peel_to_commit()
        .context("resolving fetched dest branch to a commit")?
        .id();
    let boundary =
        match dest_resume_point_for_branch(repo, source_tip, dest_tip, branch, state_key)? {
            Ok(boundary) => boundary,
            Err(ResumeRefusal::ForeignNewestMirrorMarker {
                branch: foreign,
                marker,
            }) => anyhow::bail!(
                "gitprism resolve: {}",
                foreign_mirror_marker_message(
                    branch,
                    &foreign,
                    marker,
                    config.branches.iter().any(|b| b == branch),
                )
            ),
            Err(refusal) => anyhow::bail!(
                "dest branch {branch:?} is not safe to build on{}",
                refusal.inconclusive_note()
            ),
        };
    let pending = pending_commits(repo, boundary, source_tip)?;

    // decisions/0037's addendum (F-03): the same pre-pass `sync` runs before
    // building or pushing anything for this branch, over the identical
    // pending list — refuses the whole resolve, before any commit is built
    // or dest is touched, rather than pushing a clean prefix filtered only
    // by the pinned policy.
    if let Some(mismatch) =
        find_control_file_policy_mismatch(repo, &pending, state_key, ignore_raw)?
    {
        anyhow::bail!(
            "gitprism resolve: {}",
            policy_mismatch_message(branch, &mismatch)
        );
    }

    // decisions/0052 Step 9: never replay commits `sync` would reuse.
    if let Some(refusal) = resolve_start_reuse_refusal(
        repo,
        source_root,
        config,
        state_key,
        &pending,
        boundary,
        dest_tip,
        branch,
    )? {
        anyhow::bail!("gitprism resolve: {refusal}");
    }

    let build = build_pending_dest_tip(
        repo,
        config,
        exclude_list,
        boundary,
        dest_tip,
        source_tip,
        source_root,
        branch,
        state_key,
    )?;
    let Some(conflict) = build.conflict else {
        anyhow::bail!(
            "gitprism resolve: {branch:?} <- {branch:?} has no source-to-dest conflict to resolve"
        )
    };
    let dest_base = build.new_tip.unwrap_or(dest_tip);
    let (source_oid, paths) = (conflict.commit, conflict.paths);
    if dest_base != dest_tip {
        // decisions/0039 narrows 0038's resolve.rs guidance: force here
        // would require positively detecting a source-side rewrite, which
        // only `sync_pair_to_dest`'s fresh resume-point computation ever
        // does. `resolve` resumes an already-open conflict instead, so
        // every resolve.rs push — round-tripped or mirror-only — stays
        // fast-forward-only, unconditionally.
        match git::push(
            source_root,
            &dest_url,
            dest_base,
            branch,
            PushMode::FastForwardOnly,
        )? {
            git::PushOutcome::Accepted => {}
            git::PushOutcome::RejectedRefMoved => anyhow::bail!(
                "gitprism resolve: clean source-to-dest commits before {source_oid} lost a fast-forward race; run sync again"
            ),
        }
    }

    let source_commit = repo.find_commit(source_oid)?;
    let filtered_parent = match source_commit.parent(0) {
        Ok(source_parent) => {
            filter_tree(repo, &source_parent.tree()?, Path::new(""), exclude_list)?
        }
        Err(_) => repo.treebuilder(None)?.write()?,
    };
    let filtered_source = filter_tree(repo, &source_commit.tree()?, Path::new(""), exclude_list)?;
    let signature = Signature::now(&config.committer.name, &config.committer.email)?;
    let synthetic_base = repo.commit(
        None,
        &signature,
        &signature,
        "gitprism resolve: filtered source base",
        &repo.find_tree(filtered_parent)?,
        &[],
    )?;
    let synthetic_base_commit = repo.find_commit(synthetic_base)?;
    let base_commit = repo.commit(
        None,
        &signature,
        &signature,
        "gitprism resolve: destination base",
        &repo.find_commit(dest_base)?.tree()?,
        &[&repo.find_commit(dest_base)?],
    )?;
    let path = resolution_worktree_path()?;
    let worktree_locator = encode_worktree_locator(&path)?;
    let operation_body = format!(
        "Resolve-State: v1\nResolve-Source-Tip: {source_tip}\nResolve-Dest-Tip: {dest_tip}\nResolve-Dest-Base: {dest_base}\nResolve-Checkout-Base: {base_commit}\nResolve-Source-Commit: {source_oid}\nResolve-Patch-Commit: PLACEHOLDER\nResolve-Worktree-Path: {worktree_locator}\nResolve-Policy-SHA256: {policy_digest}\nResolve-Dest-Ref-Existed: true"
    );
    let synthetic_message = marker::build_message(
        &operation_body,
        marker::Direction::ResolveSourceToDestPatch,
        branch,
        source_oid,
        "Gitprism-Source-Commit",
        &[synthetic_base],
        filtered_source,
        &source_commit.author(),
        &signature,
        state_key,
    );
    let synthetic = repo.commit(
        None,
        &source_commit.author(),
        &signature,
        &synthetic_message,
        &repo.find_tree(filtered_source)?,
        &[&synthetic_base_commit],
    )?;
    let operation_body = operation_body.replace(
        "Resolve-Patch-Commit: PLACEHOLDER",
        &format!("Resolve-Patch-Commit: {synthetic}"),
    );
    let state_message = marker::build_message(
        &operation_body,
        marker::Direction::ResolveSourceToDestState,
        branch,
        source_oid,
        "Gitprism-Source-Commit",
        &[base_commit],
        repo.find_commit(base_commit)?.tree_id(),
        &source_commit.author(),
        &signature,
        state_key,
    );
    let base_tree = repo.find_commit(base_commit)?.tree()?;
    let state_commit = repo.commit(
        None,
        &source_commit.author(),
        &signature,
        &state_message,
        &base_tree,
        &[&repo.find_commit(base_commit)?],
    )?;
    let refname = format!("refs/gitprism/resolve/source-to-dest/{branch}");
    repo.reference(&refname, state_commit, true, "gitprism resolve: start")?;
    if let Err(error) = reserve_resolution_worktree_path(&path) {
        let mut recovery = Vec::new();
        if let Err(cleanup_error) = delete_resolve_state_ref(repo, &refname) {
            recovery.push(cleanup_error);
        }
        return Err(crate::commands::setup::with_recovery_failures(
            error, recovery,
        ));
    }
    if let Err(error) = git::worktree_add(source_root, &path, state_commit) {
        let mut recovery = Vec::new();
        if let Err(cleanup_error) = delete_resolve_state_ref(repo, &refname) {
            recovery.push(cleanup_error);
        }
        if let Err(remove_error) = fs::remove_dir(&path) {
            recovery.push(anyhow::Error::new(remove_error).context(format!(
                "removing reserved resolution worktree path {} during cleanup",
                path.display()
            )));
        }
        return Err(crate::commands::setup::with_recovery_failures(
            error, recovery,
        ));
    }
    let worktree_repo = match validate_registered_worktree(repo, &path) {
        Ok(worktree_repo) => worktree_repo,
        Err(error) => {
            let mut recovery = Vec::new();
            if let Err(cleanup_error) = delete_resolve_state_ref(repo, &refname) {
                recovery.push(cleanup_error);
            }
            if let Err(remove_error) = git::worktree_remove(source_root, &path) {
                recovery.push(remove_error.context(format!(
                    "removing resolution worktree at {} during cleanup",
                    path.display()
                )));
            }
            return Err(crate::commands::setup::with_recovery_failures(
                error.context("validating newly-created resolution worktree"),
                recovery,
            ));
        }
    };
    match git::cherry_pick_no_commit(&path, synthetic, None) {
        Ok(git::CherryPickOutcome::Clean) => {
            let operation = SourceToDestOperation {
                worktree: path,
                worktree_repo,
                state_commit,
                cherry_pick: synthetic,
                source_commit: source_oid,
                checkout_base: base_commit,
                refname,
            };
            finish_source_to_dest(
                repo,
                source_root,
                config,
                branch,
                operation,
                state_key,
                exclude_list,
                ignore_raw,
                policy_digest,
                SourceToDestFinishMode::Immediate,
            )
        }
        Ok(git::CherryPickOutcome::Conflict) => {
            write_source_to_dest_cherry_pick_head(&path, synthetic)?;
            anyhow::bail!(
                "gitprism resolve: {branch:?} source-to-dest conflict at source commit {source_oid} in {paths:?}; resolve the conflict markers in {path:?}, `git add` them, then run `gitprism resolve <branch> --direction source-to-dest --continue`"
            )
        }
        Err(error) => {
            anyhow::bail!(
                "gitprism resolve: source-to-dest operation failed ({error:#}); resolution worktree preserved at {} for inspection or manual cleanup",
                path.display()
            )
        }
    }
}

fn write_source_to_dest_cherry_pick_head(worktree: &Path, patch: Oid) -> Result<()> {
    let path = Repository::open(worktree)?.path().join("CHERRY_PICK_HEAD");
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.file_type().is_file() {
                anyhow::bail!(
                    "gitprism resolve: refusing to use a non-regular linked-worktree CHERRY_PICK_HEAD"
                );
            }
            let actual = read_state_file(&path, "linked-worktree CHERRY_PICK_HEAD")?;
            if actual.trim() != patch.to_string() {
                anyhow::bail!(
                    "gitprism resolve: linked worktree already has a different CHERRY_PICK_HEAD"
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .with_context(|| format!("creating {}", path.display()))?;
            use std::io::Write as _;
            writeln!(file, "{patch}").with_context(|| format!("writing {}", path.display()))?;
        }
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish_source_to_dest(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    operation: SourceToDestOperation,
    state_key: &marker::StateKey,
    exclude_list: &exclude::ExcludeList,
    ignore_raw: &str,
    policy_digest: &str,
    finish_mode: SourceToDestFinishMode,
) -> Result<()> {
    let worktree_repo = &operation.worktree_repo;
    let state = worktree_repo.head()?.peel_to_commit()?;
    if state.id() != operation.state_commit {
        anyhow::bail!(
            "gitprism resolve: resolution worktree HEAD no longer matches its authenticated operation state"
        );
    }
    if finish_mode == SourceToDestFinishMode::Continue {
        let cherry_pick_head = worktree_repo.path().join("CHERRY_PICK_HEAD");
        let actual = read_state_file(&cherry_pick_head, "linked-worktree CHERRY_PICK_HEAD")
            .with_context(|| {
            "gitprism resolve: source-to-dest continuation requires the authenticated cherry-pick to still be active"
        })?;
        if actual.trim() != operation.cherry_pick.to_string() {
            anyhow::bail!(
                "gitprism resolve: linked worktree CHERRY_PICK_HEAD does not name the authenticated source-to-dest patch"
            );
        }
    }
    if worktree_repo.index()?.has_conflicts() {
        anyhow::bail!(
            "gitprism resolve: source-to-dest resolution still has unresolved conflicts in {:?}",
            operation.worktree
        );
    }
    let checkout_base = state
        .parent(0)
        .context("resolving authenticated source-to-dest checkout base")?;
    let dest_base = checkout_base
        .parent(0)
        .context("resolving original destination tip")?;
    let index_tree = worktree_repo.index()?.write_tree()?;
    let resolved_tree = repo.find_tree(index_tree)?;
    validate_operation_state(
        repo,
        branch,
        &operation,
        &state,
        &checkout_base,
        dest_base.id(),
        policy_digest,
        state_key,
        exclude_list,
    )?;
    reject_excluded_edits(repo, &checkout_base.tree()?, &resolved_tree, exclude_list)?;
    let source_commit = repo.find_commit(operation.source_commit)?;
    // decisions/0037's addendum (F-03): re-checked directly against the
    // commit actually being pushed, not only relied on transitively via
    // `start_source_to_dest`'s own pre-pass — a `--continue` invocation
    // never runs that pre-pass itself, so finishing must not depend on it
    // having run in some earlier process.
    if let Some(mismatch) =
        find_control_file_policy_mismatch(repo, &[operation.source_commit], state_key, ignore_raw)?
    {
        anyhow::bail!(
            "gitprism resolve: {}",
            policy_mismatch_message(branch, &mismatch)
        );
    }
    // decisions/0052 Step 9: another branch may have projected this commit
    // while the worktree was open. Operator state is left untouched.
    if let Some(refusal) = resolve_finish_reuse_refusal(
        repo,
        source_root,
        config,
        state_key,
        operation.source_commit,
        dest_base.id(),
    )? {
        anyhow::bail!(
            "gitprism resolve: {refusal}; pushing this resolution would publish a second, \
             incomparable copy of it. Save your resolution from {worktree}, remove the operation \
             with `git worktree remove --force {worktree}`, then run `gitprism sync`",
            worktree = operation.worktree.display()
        );
    }
    let new_dest = build_dest_commit(
        repo,
        config,
        dest_base.id(),
        &source_commit,
        resolved_tree.id(),
        branch,
        state_key,
    )?;
    // decisions/0039: `resolve` never runs `sync_pair_to_dest`'s rewrite
    // detection, so this stays fast-forward-only regardless of branch role.
    match git::push(
        source_root,
        &config.dest_url()?,
        new_dest,
        branch,
        PushMode::FastForwardOnly,
    )
    .with_context(|| {
        format!(
            "source-to-dest push failed; resolution worktree and authenticated state remain at {}",
            operation.worktree.display()
        )
    })? {
        git::PushOutcome::Accepted => {
            if let Err(error) = validate_registered_worktree(repo, &operation.worktree) {
                anyhow::bail!(
                    "gitprism resolve: destination push succeeded as {new_dest}, but cleanup was refused because the authenticated resolution worktree changed ({error:#}); operation state and worktree remain at {}",
                    operation.worktree.display()
                );
            }
            if let Err(error) = git::worktree_remove(source_root, &operation.worktree) {
                anyhow::bail!(
                    "gitprism resolve: destination push succeeded as {new_dest}, but cleanup failed ({error:#}); operation state and worktree remain at {}",
                    operation.worktree.display()
                );
            }
            if let Err(error) = repo
                .find_reference(&operation.refname)
                .and_then(|mut reference| reference.delete())
            {
                anyhow::bail!(
                    "gitprism resolve: destination push succeeded as {new_dest}, but cleanup of authenticated operation state failed ({error:#}); remove ref {} after inspection",
                    operation.refname
                );
            }
            Ok(())
        }
        git::PushOutcome::RejectedRefMoved => anyhow::bail!(
            "gitprism resolve: source-to-dest resolution committed locally as {new_dest}, but dest moved; copy or save the staged resolution from {}, remove that linked worktree, rerun `gitprism resolve <branch> --direction source-to-dest` against the new destination, then reapply the resolution",
            operation.worktree.display()
        ),
    }
}

fn reject_excluded_edits(
    repo: &Repository,
    base: &git2::Tree<'_>,
    resolved: &git2::Tree<'_>,
    exclude_list: &exclude::ExcludeList,
) -> Result<()> {
    let diff = repo.diff_tree_to_tree(Some(base), Some(resolved), None)?;
    let mut excluded = Vec::new();
    for delta in diff.deltas() {
        for path_bytes in [delta.old_file().path_bytes(), delta.new_file().path_bytes()]
            .into_iter()
            .flatten()
        {
            let path = git::path_from_git_bytes(path_bytes)?;
            if exclude_list.is_excluded(path, false) {
                excluded.push(git::escape_bytes(path_bytes));
            }
        }
    }
    excluded.sort();
    excluded.dedup();
    if !excluded.is_empty() {
        anyhow::bail!(
            "gitprism resolve: human resolution edits excluded paths {:?}; restore those paths to their destination-base contents before continuing",
            excluded
        );
    }
    Ok(())
}

fn resolution_worktree_path() -> Result<PathBuf> {
    let root = fs::canonicalize(std::env::temp_dir())
        .context("canonicalizing the temporary directory for resolution worktrees")?;
    let pid = std::process::id();
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    for offset in 0..1024u128 {
        let path = root.join(format!(
            "gitprism-resolve-{pid}-{}",
            start.saturating_add(offset)
        ));
        if !path.exists() {
            return Ok(path);
        }
    }
    anyhow::bail!("unable to reserve a unique gitprism resolution worktree path")
}

fn reserve_resolution_worktree_path(path: &Path) -> Result<()> {
    fs::create_dir(path).with_context(|| {
        format!(
            "reserving the signed gitprism resolution worktree path {}",
            path.display()
        )
    })
}

fn encode_worktree_locator(path: &Path) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(hex_encode(path.as_os_str().as_bytes()))
    }
    #[cfg(not(unix))]
    {
        let text = path
            .to_str()
            .context("resolution worktree path is not representable as UTF-8")?;
        Ok(hex_encode(text.as_bytes()))
    }
}

fn decode_worktree_locator(raw: &str) -> Result<PathBuf> {
    let bytes = hex_decode(raw).context("authenticated resolution worktree locator is invalid")?;
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(OsStr::from_bytes(&bytes)))
    }
    #[cfg(not(unix))]
    {
        let text = std::str::from_utf8(&bytes)
            .context("authenticated resolution worktree path is not valid UTF-8")?;
        Ok(PathBuf::from(text))
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0xf) as usize] as char);
    }
    encoded
}

fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    raw.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some((hex_digit(pair[0])? << 4) | hex_digit(pair[1])?))
        .collect()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn find_source_to_dest_operation(
    repo: &Repository,
    branch: &str,
    key: &marker::StateKey,
) -> Result<SourceToDestOperation> {
    let refname = format!("refs/gitprism/resolve/source-to-dest/{branch}");
    let state = repo
        .find_reference(&refname)
        .with_context(|| {
            format!("reading authenticated source-to-dest operation ref for {branch:?}")
        })?
        .peel_to_commit()
        .context("resolving authenticated source-to-dest operation")?;
    let Some(source_commit) = marker::verify(
        &state,
        branch,
        &[marker::Direction::ResolveSourceToDestState],
        None,
        key,
    ) else {
        anyhow::bail!(
            "gitprism resolve: source-to-dest operation ref failed authenticated verification"
        );
    };
    let message = std::str::from_utf8(state.message_bytes()).with_context(|| {
        format!(
            "authenticated source-to-dest operation state commit {} has a non-UTF-8 message",
            state.id()
        )
    })?;
    let body = marker::parse(message)
        .context("parsing source-to-dest operation state")?
        .body;
    let fields = parse_operation_state(&body)?;
    let checkout_base = fields
        .get("Resolve-Checkout-Base")
        .and_then(|value| Oid::from_str(value).ok())
        .context("source-to-dest operation has no valid checkout base")?;
    let patch = fields
        .get("Resolve-Patch-Commit")
        .and_then(|value| Oid::from_str(value).ok())
        .context("source-to-dest operation has no valid patch commit")?;
    let locator = fields
        .get("Resolve-Worktree-Path")
        .context("source-to-dest operation has no authenticated worktree locator")?;
    let worktree = decode_worktree_locator(locator)?;
    let worktree_repo = validate_registered_worktree(repo, &worktree)?;
    let head_id = {
        let head = worktree_repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .context("resolving the authenticated resolution worktree HEAD")?;
        head.id()
    };
    if head_id != state.id() {
        anyhow::bail!(
            "gitprism resolve: authenticated resolution worktree HEAD does not match its operation state"
        );
    }
    Ok(SourceToDestOperation {
        worktree,
        worktree_repo,
        state_commit: state.id(),
        cherry_pick: patch,
        source_commit,
        checkout_base,
        refname,
    })
}

fn validate_registered_worktree(repo: &Repository, worktree: &Path) -> Result<Repository> {
    if !worktree.is_absolute() {
        anyhow::bail!("authenticated resolution worktree path is not absolute");
    }
    let canonical_worktree = fs::canonicalize(worktree).with_context(|| {
        format!(
            "resolving authenticated resolution worktree path {}",
            worktree.display()
        )
    })?;
    if canonical_worktree != worktree {
        anyhow::bail!(
            "authenticated resolution worktree path {} is a symlink or path substitution",
            worktree.display()
        );
    }
    let metadata = fs::symlink_metadata(worktree)?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        anyhow::bail!(
            "authenticated resolution worktree {} is not a real directory",
            worktree.display()
        );
    }
    let worktree_git = worktree.join(".git");
    let git_metadata = fs::symlink_metadata(&worktree_git).with_context(|| {
        format!(
            "reading authenticated resolution worktree metadata {}",
            worktree_git.display()
        )
    })?;
    if !git_metadata.file_type().is_file() || git_metadata.file_type().is_symlink() {
        anyhow::bail!(
            "authenticated resolution worktree {} has unsafe Git metadata",
            worktree.display()
        );
    }
    let expected_common = fs::canonicalize(repo.commondir())?;
    let worktrees = expected_common.join("worktrees");
    let entries = fs::read_dir(&worktrees).with_context(|| {
        format!(
            "reading registered Git worktrees in {}",
            worktrees.display()
        )
    })?;
    for entry in entries {
        let metadata_dir = entry?.path();
        let metadata = fs::symlink_metadata(&metadata_dir)?;
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let gitdir_path = metadata_dir.join("gitdir");
        let Ok(raw) = read_state_file(&gitdir_path, "linked-worktree gitdir") else {
            continue;
        };
        let mut gitdir = PathBuf::from(raw.trim());
        if gitdir.is_relative() {
            gitdir = metadata_dir.join(gitdir);
        }
        let Ok(gitdir) = fs::canonicalize(gitdir) else {
            continue;
        };
        if gitdir != fs::canonicalize(&worktree_git)? {
            continue;
        }
        let worktree_git_contents = read_state_file(&worktree_git, "linked worktree .git")?;
        let pointer = worktree_git_contents
            .trim()
            .strip_prefix("gitdir: ")
            .context("linked worktree .git file has no gitdir pointer")?;
        let pointer = PathBuf::from(pointer);
        let pointer = if pointer.is_absolute() {
            pointer
        } else {
            worktree.join(pointer)
        };
        if fs::canonicalize(pointer)? != fs::canonicalize(&metadata_dir)? {
            anyhow::bail!(
                "authenticated resolution worktree {} has a Git pointer that does not match its registered metadata",
                worktree.display()
            );
        }
        let worktree_repo = Repository::open(worktree)
            .with_context(|| format!("opening linked worktree {}", worktree.display()))?;
        if fs::canonicalize(worktree_repo.commondir())? != expected_common {
            anyhow::bail!(
                "authenticated resolution worktree {} is registered to a different Git repository",
                worktree.display()
            );
        }
        return Ok(worktree_repo);
    }
    anyhow::bail!(
        "authenticated resolution worktree {} is not registered by this Git repository",
        worktree.display()
    )
}

fn parse_operation_state(body: &str) -> Result<std::collections::HashMap<String, String>> {
    const KEYS: [&str; 10] = [
        "Resolve-State",
        "Resolve-Source-Tip",
        "Resolve-Dest-Tip",
        "Resolve-Dest-Base",
        "Resolve-Checkout-Base",
        "Resolve-Source-Commit",
        "Resolve-Patch-Commit",
        "Resolve-Worktree-Path",
        "Resolve-Policy-SHA256",
        "Resolve-Dest-Ref-Existed",
    ];
    let lines: Vec<&str> = body.lines().collect();
    if lines.len() != KEYS.len() {
        anyhow::bail!(
            "source-to-dest operation state must contain exactly {} canonical fields",
            KEYS.len()
        );
    }
    let mut fields = std::collections::HashMap::new();
    for (line, key) in lines.iter().zip(KEYS.iter()) {
        let prefix = format!("{key}: ");
        let value = line
            .strip_prefix(&prefix)
            .filter(|value| !value.is_empty())
            .with_context(|| {
                format!("source-to-dest operation state field {key} is missing or out of order")
            })?;
        if fields.insert((*key).to_owned(), value.to_owned()).is_some() {
            anyhow::bail!("duplicate source-to-dest operation state field {key}");
        }
    }
    Ok(fields)
}

#[allow(clippy::too_many_arguments)]
fn validate_operation_state(
    repo: &Repository,
    branch: &str,
    operation: &SourceToDestOperation,
    state: &git2::Commit<'_>,
    checkout_base: &git2::Commit<'_>,
    dest_base: Oid,
    policy_digest: &str,
    key: &marker::StateKey,
    exclude_list: &exclude::ExcludeList,
) -> Result<()> {
    let Some(source_commit) = marker::verify(
        state,
        branch,
        &[marker::Direction::ResolveSourceToDestState],
        None,
        key,
    ) else {
        anyhow::bail!(
            "gitprism resolve: synthetic source-to-dest commit failed authenticated verification"
        );
    };
    if source_commit != operation.source_commit {
        anyhow::bail!(
            "gitprism resolve: authenticated operation source commit does not match its cherry-pick state"
        );
    }
    if marker::verify(
        &repo.find_commit(operation.cherry_pick)?,
        branch,
        &[marker::Direction::ResolveSourceToDestPatch],
        Some(operation.source_commit),
        key,
    ) != Some(operation.source_commit)
    {
        anyhow::bail!(
            "gitprism resolve: synthetic source-to-dest patch failed authenticated verification"
        );
    }
    let patch = repo.find_commit(operation.cherry_pick)?;
    let source = repo.find_commit(operation.source_commit)?;
    let expected_parent_tree = match source.parent(0) {
        Ok(parent) => filter_tree(repo, &parent.tree()?, Path::new(""), exclude_list)?,
        Err(_) => repo.treebuilder(None)?.write()?,
    };
    let expected_source_tree = filter_tree(repo, &source.tree()?, Path::new(""), exclude_list)?;
    let patch_parent = patch.parent_id(0)?;
    if repo.find_commit(patch_parent)?.tree_id() != expected_parent_tree
        || patch.tree_id() != expected_source_tree
    {
        anyhow::bail!(
            "gitprism resolve: synthetic source-to-dest patch no longer matches the filtered source commit"
        );
    }
    let message = std::str::from_utf8(state.message_bytes()).with_context(|| {
        format!(
            "authenticated source-to-dest operation state commit {} has a non-UTF-8 message",
            state.id()
        )
    })?;
    let body = marker::parse(message)
        .context("parsing authenticated source-to-dest operation state")?
        .body;
    let fields = parse_operation_state(&body)?;
    let source_commit_text = operation.source_commit.to_string();
    let checkout_base_text = checkout_base.id().to_string();
    let dest_base_text = dest_base.to_string();
    if fields.get("Resolve-State") != Some(&"v1".to_owned())
        || fields.get("Resolve-Policy-SHA256") != Some(&policy_digest.to_owned())
        || fields.get("Resolve-Source-Commit") != Some(&source_commit_text)
        || fields.get("Resolve-Checkout-Base") != Some(&checkout_base_text)
        || fields.get("Resolve-Dest-Base") != Some(&dest_base_text)
        || fields.get("Resolve-Patch-Commit") != Some(&operation.cherry_pick.to_string())
        || fields.get("Resolve-Dest-Ref-Existed") != Some(&"true".to_owned())
        || state.id() != operation.state_commit
        || state.parent_id(0)? != checkout_base.id()
        || state.tree_id() != checkout_base.tree_id()
        || checkout_base.parent_id(0)? != dest_base
        || checkout_base.tree_id() != repo.find_commit(dest_base)?.tree_id()
    {
        anyhow::bail!(
            "gitprism resolve: authenticated source-to-dest operation state is stale or uses a different policy"
        );
    }
    let source_tip = repo
        .find_branch(branch, git2::BranchType::Local)?
        .get()
        .peel_to_commit()?
        .id()
        .to_string();
    if fields.get("Resolve-Source-Tip") != Some(&source_tip) {
        anyhow::bail!(
            "gitprism resolve: source branch moved since this source-to-dest resolution started"
        );
    }
    let recorded_base = Oid::from_str(
        fields
            .get("Resolve-Dest-Base")
            .map(String::as_str)
            .unwrap_or(""),
    )
    .context("parsing recorded source-to-dest destination base")?;
    if recorded_base != dest_base || checkout_base.parent_count() != 1 {
        anyhow::bail!(
            "gitprism resolve: source-to-dest operation base no longer matches its authenticated state"
        );
    }
    if checkout_base.id() != operation.checkout_base {
        anyhow::bail!(
            "gitprism resolve: resolution worktree HEAD no longer matches its authenticated checkout base"
        );
    }
    let recorded_tip = Oid::from_str(
        fields
            .get("Resolve-Dest-Tip")
            .map(String::as_str)
            .unwrap_or(""),
    )
    .context("parsing recorded source-to-dest destination tip")?;
    repo.find_commit(recorded_tip)
        .context("authenticated destination tip is no longer available")?;
    if dest_base != recorded_tip && !repo.graph_descendant_of(dest_base, recorded_tip)? {
        anyhow::bail!(
            "gitprism resolve: authenticated destination base no longer descends from its recorded destination tip"
        );
    }
    Ok(())
}

fn resolve_start(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    cherry_pick_head: &Path,
    state_key: &marker::StateKey,
) -> Result<()> {
    if cherry_pick_head.exists() {
        anyhow::bail!(
            "gitprism resolve: a cherry-pick is already in progress for {branch:?} — resolve its conflicts and run `gitprism resolve <branch> --continue`, or `git cherry-pick --abort` to cancel and start over"
        );
    }
    require_branch_checked_out(repo, branch)?;

    let dest_url = config.dest_url()?;
    git::fetch(source_root, &dest_url, branch)
        .with_context(|| format!("fetching dest branch {branch:?} from configured remote"))?;
    let dest_tip = repo
        .find_reference("FETCH_HEAD")
        .context("reading FETCH_HEAD after fetch")?
        .peel_to_commit()
        .context("resolving fetched dest branch to a commit")?
        .id();
    let source_tip = repo
        .find_branch(branch, git2::BranchType::Local)
        .with_context(|| format!("resolving source branch {branch:?}"))?
        .get()
        .peel_to_commit()
        .with_context(|| format!("resolving source branch {branch:?} to a commit"))?
        .id();

    // Sync's dest→source path does build a prefix chain
    // (build_pending_source_tip); resolve deliberately takes only
    // pending.first() per invocation (decisions/0015), so there's nothing
    // to unify here.
    let pending = pending_dest_commits(repo, source_tip, dest_tip, branch, state_key)
        .with_context(|| format!("finding dest commits pending for branch {branch:?}"))?;
    let Some(&dest_oid) = pending.first() else {
        anyhow::bail!(
            "gitprism resolve: {branch:?} <- {branch:?} has nothing pending from dest — nothing to resolve"
        );
    };

    let dest_commit = repo
        .find_commit(dest_oid)
        .context("resolving the dest commit to cherry-pick")?;
    let mainline = (dest_commit.parent_count() > 1).then_some(1);

    match git::cherry_pick(
        source_root,
        dest_oid,
        mainline,
        &config.committer.name,
        &config.committer.email,
    )
    .with_context(|| format!("cherry-picking dest commit {dest_oid} onto source"))?
    {
        CherryPickOutcome::Clean => {
            finish(repo, source_root, config, branch, dest_oid, state_key)?;
            Ok(())
        }
        CherryPickOutcome::Conflict => {
            let conflicted_paths = conflicted_paths(repo)?;
            anyhow::bail!(
                "gitprism resolve: {branch:?} <- {branch:?} hit a real conflict cherry-picking dest commit {dest_oid} — resolve the conflict markers in {conflicted_paths:?}, `git add` them, then run `gitprism resolve <branch> --continue`"
            );
        }
    }
}

fn resolve_continue(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    cherry_pick_head: &Path,
    state_key: &marker::StateKey,
) -> Result<()> {
    if !cherry_pick_head.exists() {
        anyhow::bail!(
            "gitprism resolve: no cherry-pick in progress for {branch:?} — run `gitprism resolve <branch>` first"
        );
    }
    require_branch_checked_out(repo, branch)?;

    let dest_oid_raw = read_state_file(cherry_pick_head, "CHERRY_PICK_HEAD")
        .context("reading CHERRY_PICK_HEAD")?
        .trim()
        .to_string();
    let dest_oid = Oid::from_str(&dest_oid_raw)
        .with_context(|| format!("parsing CHERRY_PICK_HEAD contents {dest_oid_raw:?}"))?;

    // CHERRY_PICK_HEAD only records *some* commit real git is mid-picking —
    // it has no idea whether that's the commit `resolve_start` actually
    // chose. Without this check, a cherry-pick a human started by hand
    // (unrelated to this pair, or the wrong one entirely) would get stamped
    // with a `Gitprism-Dest-Commit` trailer as if it were the pair's own
    // next pending commit, corrupting resume/loop-prevention for both
    // directions from then on (decisions/0003). A conflicted (or not-yet-
    // committed) cherry-pick never advances HEAD — only `CHERRY_PICK_HEAD`
    // records which commit is being picked, which is exactly why both exist
    // as separate things — so the current HEAD is still the very same
    // source_tip `resolve_start` cherry-picked onto.
    let source_tip = repo
        .head()
        .context("resolving HEAD")?
        .peel_to_commit()
        .context("resolving HEAD to a commit")?
        .id();
    let dest_url = config.dest_url()?;
    git::fetch(source_root, &dest_url, branch)
        .with_context(|| format!("fetching dest branch {branch:?} from configured remote"))?;
    let dest_tip = repo
        .find_reference("FETCH_HEAD")
        .context("reading FETCH_HEAD after fetch")?
        .peel_to_commit()
        .context("resolving fetched dest branch to a commit")?
        .id();
    // Same as resolve_start — resolve deliberately takes only
    // pending.first(), so nothing here duplicates sync's prefix-replay loop.
    let pending = pending_dest_commits(repo, source_tip, dest_tip, branch, state_key)
        .with_context(|| format!("finding dest commits pending for branch {branch:?}"))?;
    if pending.first() != Some(&dest_oid) {
        anyhow::bail!(
            "gitprism resolve: the in-progress cherry-pick (CHERRY_PICK_HEAD names {dest_oid}) doesn't match {branch:?}'s expected next pending dest commit ({:?}) — this doesn't look like a cherry-pick `gitprism resolve` itself started; finish or abort it manually with plain `git cherry-pick --continue`/`--abort` instead of through gitprism",
            pending.first()
        );
    }

    if repo
        .index()
        .context("reading the repo's index")?
        .has_conflicts()
    {
        let conflicted_paths = conflicted_paths(repo)?;
        anyhow::bail!(
            "gitprism resolve: {branch:?} still has unresolved conflicts in {conflicted_paths:?} — resolve them and `git add` before running `gitprism resolve <branch> --continue` again"
        );
    }

    match git::cherry_pick_continue(source_root, &config.committer.name, &config.committer.email)
        .context("finishing the cherry-pick")?
    {
        CherryPickOutcome::Clean => finish(repo, source_root, config, branch, dest_oid, state_key),
        CherryPickOutcome::Conflict => {
            let conflicted_paths = conflicted_paths(repo)?;
            anyhow::bail!(
                "gitprism resolve: {branch:?} still has unresolved conflicts in {conflicted_paths:?} — resolve them and `git add` before running `gitprism resolve <branch> --continue` again"
            );
        }
    }
}

/// Every path the repo's index currently reports as conflicted — used only
/// to make an error message actionable, not for any control-flow decision.
fn conflicted_paths(repo: &Repository) -> Result<Vec<String>> {
    let index = repo.index().context("reading the repo's index")?;
    let conflicts = index.conflicts().context("reading the index's conflicts")?;
    let mut paths = Vec::new();
    let mut conflict_count = 0;
    let mut raw_path_bytes: usize = 0;
    for conflict in conflicts {
        conflict_count += 1;
        if conflict_count > limits::MAX_CONFLICT_RECORDS {
            anyhow::bail!(
                "index conflict reporting exceeds the {} record limit",
                limits::MAX_CONFLICT_RECORDS
            );
        }
        let conflict = conflict.context("reading an index conflict entry")?;
        if let Some(entry) = conflict.ancestor.or(conflict.our).or(conflict.their) {
            raw_path_bytes = raw_path_bytes.saturating_add(entry.path.len());
            if raw_path_bytes > limits::MAX_CONFLICT_PATH_BYTES {
                anyhow::bail!(
                    "index conflict paths exceed the {} byte limit",
                    limits::MAX_CONFLICT_PATH_BYTES
                );
            }
            paths.push(git::escape_bytes(&entry.path));
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Replaces whatever commit git's own cherry-pick (clean or, after
/// [`resolve_continue`], human-resolved) just left on `branch` with
/// gitprism's own commit — same tree, but original author preserved,
/// gitprism's configured identity as committer, and the `Gitprism-Dest-Commit`
/// trailer appended (decisions/0003, 0010, 0015), via the exact same
/// `build_source_commit` `sync` itself uses. Then pushes it to source,
/// ff-only (decisions/0009) — a single attempt, not `sync`'s
/// refetch-and-recompute retry loop, since `resolve` is a rare,
/// human-supervised path (decisions/0015's "Consequences").
fn finish(
    repo: &Repository,
    source_root: &Path,
    config: &Config,
    branch: &str,
    dest_oid: Oid,
    state_key: &marker::StateKey,
) -> Result<()> {
    let dest_commit = repo
        .find_commit(dest_oid)
        .context("resolving the cherry-picked dest commit")?;
    let head_commit = repo
        .head()
        .context("resolving HEAD after the cherry-pick")?
        .peel_to_commit()
        .context("resolving HEAD to a commit after the cherry-pick")?;
    let parent = head_commit
        .parent_id(0)
        .context("resolving the cherry-pick's parent commit")?;
    let tree_oid = head_commit.tree_id();

    let new_oid = build_source_commit(
        repo,
        config,
        parent,
        &dest_commit,
        tree_oid,
        branch,
        state_key,
    )?;

    // An atomic compare-and-swap, not a blind force-write: the commit being
    // replaced is this very operation's own just-created artifact (git's
    // auto-commit from the cherry-pick), not independent work, so there's
    // nothing to lose by moving the branch to gitprism's replacement of it —
    // but only if `refname` still names that exact commit at write time.
    // `current_id: head_commit.id()` makes libgit2 itself reject the update
    // (`GIT_EMODIFIED`) if something else moved the branch in the meantime
    // (e.g. a concurrent local commit), rather than silently overwriting it.
    let refname = format!("refs/heads/{branch}");
    repo.reference_matching(
        &refname,
        new_oid,
        true,
        head_commit.id(),
        "gitprism resolve: finish",
    )
    .with_context(|| {
        format!(
            "advancing local branch {branch:?} from {} to {new_oid}",
            head_commit.id()
        )
    })?;
    let new_commit = repo
        .find_commit(new_oid)
        .context("resolving the newly built commit")?;
    repo.set_head(&refname)
        .with_context(|| format!("pointing HEAD back at {refname:?}"))?;
    repo.checkout_tree(new_commit.as_object(), None)
        .context("checking out gitprism's replacement commit")?;
    crate::policy::restore_control_files_exact(repo, &new_commit.tree()?)?;

    let source_url = config.source_url()?;
    // Always round-tripped (only `Direction::DestToSource` reaches `finish`,
    // and that direction only ever operates on `config.branches` entries) —
    // fast-forward-only per decisions/0038, unconditionally.
    match git::push(
        source_root,
        &source_url,
        new_oid,
        branch,
        PushMode::FastForwardOnly,
    )? {
        git::PushOutcome::Accepted => Ok(()),
        git::PushOutcome::RejectedRefMoved => anyhow::bail!(
            "gitprism resolve: {branch:?} was resolved and committed locally, but pushing it to the configured source remote was rejected as a non-fast-forward — fetch/rebase source and push {branch:?} manually"
        ),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::testutil::{
        bare_repo_with_a_commit_on, bare_source_remote_seeded_at, checkout_head_exact,
        source_grafted_onto, write_config,
    };

    #[test]
    fn hostile_branch_names_are_displayed_outside_literal_operator_commands() {
        let branch = "feature-$(touch-pwned)";
        git::validate_branch_name(branch).expect("the hostile test branch remains a valid ref");
        let dir = tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();

        let error = require_branch_checked_out(&repo, branch)
            .expect_err("an unborn repository cannot have the requested branch checked out");
        let rendered = format!("{error:#}");

        assert!(rendered.contains(&format!("branch {branch:?}")));
        assert!(rendered.contains("`git checkout <branch>`"));
        assert!(!rendered.contains(&format!("`git checkout {branch}`")));
    }

    #[test]
    fn legacy_source_to_dest_operation_state_is_rejected_without_a_worktree_locator() {
        let legacy = "Resolve-State: v1\nResolve-Source-Tip: 0000000000000000000000000000000000000000\nResolve-Dest-Tip: 0000000000000000000000000000000000000000\nResolve-Dest-Base: 0000000000000000000000000000000000000000\nResolve-Checkout-Base: 0000000000000000000000000000000000000000\nResolve-Source-Commit: 0000000000000000000000000000000000000000\nResolve-Patch-Commit: 0000000000000000000000000000000000000000\nResolve-Policy-SHA256: 0000000000000000000000000000000000000000000000000000000000000000\nResolve-Dest-Ref-Existed: true";
        assert!(parse_operation_state(legacy).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn conflicted_paths_preserves_invalid_index_bytes() {
        use git2::{IndexEntry, IndexTime};

        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let blob = repo.blob(b"conflict").unwrap();
        let path = b"conflicted-\xff.txt";
        let mut index = repo.index().unwrap();
        for stage in 1..=3 {
            index
                .add(&IndexEntry {
                    ctime: IndexTime::new(0, 0),
                    mtime: IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: 0o100644,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id: blob,
                    flags: (stage as u16) << 12,
                    flags_extended: 0,
                    path: path.to_vec(),
                })
                .unwrap();
        }
        index.write().unwrap();

        assert_eq!(
            conflicted_paths(&repo).unwrap(),
            vec!["conflicted-\\xFF.txt"]
        );
    }

    #[test]
    fn read_state_file_accepts_a_file_at_the_byte_limit_but_rejects_one_byte_over() {
        let dir = tempfile::tempdir().unwrap();

        let at_limit = dir.path().join("at-limit");
        std::fs::write(&at_limit, vec![b'a'; limits::MAX_STATE_FILE_BYTES]).unwrap();
        let content = read_state_file(&at_limit, "state")
            .expect("a state file exactly at the byte limit must still be accepted");
        assert_eq!(content.len(), limits::MAX_STATE_FILE_BYTES);

        let over_limit = dir.path().join("over-limit");
        std::fs::write(&over_limit, vec![b'a'; limits::MAX_STATE_FILE_BYTES + 1]).unwrap();
        let error = read_state_file(&over_limit, "state")
            .expect_err("one byte over the state-file limit must be rejected");
        assert!(error.to_string().contains("byte limit"));
    }

    /// A single conflict-stage index entry at `path`, added directly rather
    /// than through a real merge — the cheapest way to synthesize the
    /// record counts/path-byte volumes `conflicted_paths`'s own limits
    /// (`MAX_CONFLICT_RECORDS`, `MAX_CONFLICT_PATH_BYTES`) need to actually
    /// trip, without a fixture with that many genuinely conflicting files.
    fn add_conflict_stage_entry(index: &mut git2::Index, blob: git2::Oid, path: Vec<u8>) {
        use git2::{IndexEntry, IndexTime};

        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: blob,
                flags: 1u16 << 12, // stage 1 ("ancestor")
                flags_extended: 0,
                path,
            })
            .unwrap();
    }

    #[test]
    fn conflicted_paths_accepts_the_record_limit_but_rejects_one_more() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let blob = repo.blob(b"x").unwrap();
        let mut index = repo.index().unwrap();

        for i in 0..limits::MAX_CONFLICT_RECORDS {
            add_conflict_stage_entry(
                &mut index,
                blob,
                format!("conflict-{i:07}.txt").into_bytes(),
            );
        }
        index.write().unwrap();
        let paths = conflicted_paths(&repo)
            .expect("exactly the conflict-record limit must still be accepted");
        assert_eq!(paths.len(), limits::MAX_CONFLICT_RECORDS);

        add_conflict_stage_entry(&mut index, blob, b"one-more.txt".to_vec());
        index.write().unwrap();
        let error = conflicted_paths(&repo)
            .expect_err("one more than the conflict-record limit must be rejected");
        assert!(error.to_string().contains("record limit"));
    }

    /// A distinct path, exactly `length` bytes long, for the path-byte-limit
    /// test below. Many moderate-length paths summing to the limit, rather
    /// than one path anywhere near it: a single index entry with a path in
    /// the megabyte range trips an unrelated libgit2 index-writer limitation
    /// (confirmed empirically — `Index::write` fails with a spurious "object
    /// not found" once a single entry's path passes roughly 8KB), which has
    /// nothing to do with gitprism's own limit and isn't something gitprism's
    /// production code ever constructs; many short, distinct paths avoid it
    /// while still exercising the exact same cumulative-byte check.
    fn fixed_length_conflict_path(index: usize, length: usize) -> Vec<u8> {
        let mut path = format!("{index:06}-").into_bytes();
        assert!(path.len() <= length, "index prefix must fit in `length`");
        path.resize(length, b'a');
        path
    }

    #[test]
    fn conflicted_paths_accepts_the_path_byte_limit_but_rejects_one_byte_more() {
        const PER_ENTRY_BYTES: usize = 4096;
        assert_eq!(limits::MAX_CONFLICT_PATH_BYTES % PER_ENTRY_BYTES, 0);
        let entries_at_limit = limits::MAX_CONFLICT_PATH_BYTES / PER_ENTRY_BYTES;

        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let blob = repo.blob(b"x").unwrap();
        let mut index = repo.index().unwrap();
        for i in 0..entries_at_limit {
            add_conflict_stage_entry(
                &mut index,
                blob,
                fixed_length_conflict_path(i, PER_ENTRY_BYTES),
            );
        }
        index.write().unwrap();
        let paths = conflicted_paths(&repo)
            .expect("cumulative path bytes exactly at the limit must still be accepted");
        assert_eq!(paths.len(), entries_at_limit);

        // One more single-byte path tips the cumulative total one byte past
        // the limit.
        add_conflict_stage_entry(&mut index, blob, b"z".to_vec());
        index.write().unwrap();
        let error = conflicted_paths(&repo)
            .expect_err("one byte over the cumulative path-byte limit must be rejected");
        assert!(error.to_string().contains("byte limit"));
    }

    /// Unlike `commands::sync`'s own `add_commit` fixture (which never needs
    /// to touch the working tree, since sync's cherry-pick/diff-apply work
    /// entirely against the object database), this one checks the new
    /// commit out too — `resolve`'s cherry-pick is a *real* `git` subprocess
    /// that refuses to run at all against a working tree/index that's stale
    /// relative to HEAD.
    fn add_commit(repo: &Repository, branch: &str, files: &[(&str, &str)]) -> Oid {
        let tip = repo
            .find_branch(branch, git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        let mut builder = repo.treebuilder(Some(&tip.tree().unwrap())).unwrap();
        for (name, contents) in files {
            let blob = repo.blob(contents.as_bytes()).unwrap();
            builder
                .insert(*name, blob, git2::FileMode::Blob.into())
                .unwrap();
        }
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = git2::Signature::now("A Developer", "dev@example.com").unwrap();
        let oid = repo
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                "a real change",
                &tree,
                &[&tip],
            )
            .unwrap();
        checkout_head_exact(repo);
        oid
    }

    /// An independent change landing directly on dest, conflicting with a
    /// same-named, same-path change source already made independently.
    fn add_independent_dest_commit(dest_repo: &Repository, parent: Oid, file: (&str, &str)) -> Oid {
        add_independent_dest_commit_on(dest_repo, parent, "main", file)
    }

    fn add_independent_dest_commit_on(
        dest_repo: &Repository,
        parent: Oid,
        branch: &str,
        file: (&str, &str),
    ) -> Oid {
        let parent_commit = dest_repo.find_commit(parent).unwrap();
        let mut builder = dest_repo
            .treebuilder(Some(&parent_commit.tree().unwrap()))
            .unwrap();
        let blob = dest_repo.blob(file.1.as_bytes()).unwrap();
        builder
            .insert(file.0, blob, git2::FileMode::Blob.into())
            .unwrap();
        let tree = dest_repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = git2::Signature::now("Dest Maintainer", "maintainer@example.com").unwrap();
        dest_repo
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                "conflicting change",
                &tree,
                &[&parent_commit],
            )
            .unwrap()
    }

    #[test]
    fn source_to_dest_resolution_accepts_a_mirror_only_branch_not_in_config() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);
        dest_repo
            .reference(
                "refs/heads/feature",
                dest_tip,
                true,
                "test mirror-only branch",
            )
            .unwrap();
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let main_tip = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        source_repo.branch("feature", &main_tip, false).unwrap();
        source_repo.set_head("refs/heads/feature").unwrap();
        checkout_head_exact(&source_repo);
        let source_change = add_commit(&source_repo, "feature", &[("f.txt", "source")]);
        let dest_feature =
            add_independent_dest_commit_on(&dest_repo, dest_tip, "feature", ("f.txt", "dest"));
        let source_parent = source_repo.find_commit(source_change).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let marker_message = marker::build_message(
            "gitprism test: dest -> source",
            marker::Direction::DestToSource,
            "feature",
            dest_feature,
            "Gitprism-Dest-Commit",
            &[source_change],
            source_parent.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/feature"),
                &marker_signature,
                &marker_signature,
                &marker_message,
                &source_parent.tree().unwrap(),
                &[&source_parent],
            )
            .unwrap();
        checkout_head_exact(&source_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &[]);
        let error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("configured branches must not gate source mirror-only resolution");
        let message = format!("{error:#}");
        assert!(message.contains("source-to-dest"), "message was: {message}");
        assert!(message.contains("--continue"), "message was: {message}");
        let operation =
            find_source_to_dest_operation(&source_repo, "feature", &marker::test_key())
                .unwrap_or_else(|lookup_error| {
                    panic!(
                        "run_with_direction's error was: {message}\nlooking up its operation ref failed: {lookup_error:#}"
                    )
                });
        git::worktree_remove(source_dir.path(), &operation.worktree).unwrap();
        source_repo
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn delete_resolve_state_ref_reports_a_real_deletion_failure_instead_of_swallowing_it() {
        // F-12: `start_source_to_dest`'s cleanup used to discard this same
        // failure with `let _ =`. Deleting a ref requires write access to
        // its containing directory (an unlink, not just a write to the ref
        // file itself), so revoking that is a real, deterministic failure —
        // no timing race and no process-global state, unlike forcing the
        // full `start_source_to_dest` flow's own randomized worktree path
        // to collide with injected content would require.
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let tree = repo
            .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
            .unwrap();
        let signature = Signature::now("A Developer", "dev@example.com").unwrap();
        let oid = repo
            .commit(None, &signature, &signature, "root", &tree, &[])
            .unwrap();
        let refname = "refs/gitprism/resolve/source-to-dest/feature";
        repo.reference(refname, oid, true, "test").unwrap();

        let refs_dir = repo.path().join("refs/gitprism/resolve/source-to-dest");
        fs::set_permissions(&refs_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let result = delete_resolve_state_ref(&repo, refname);

        fs::set_permissions(&refs_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let error = result.expect_err("an unwritable refs directory must fail ref deletion");
        assert!(
            format!("{error:#}").contains(refname),
            "the error must name the ref it failed to delete: {error:#}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn start_source_to_dest_reports_a_worktree_add_failure_without_a_spurious_recovery_wrapper() {
        // F-12's cleanup-aggregation change must not alter the ordinary case
        // where cleanup itself succeeds: the primary error should surface
        // exactly as before, with no "recovery also failed" wrapping.
        use std::os::unix::fs::PermissionsExt;

        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);
        dest_repo
            .reference(
                "refs/heads/feature",
                dest_tip,
                true,
                "test mirror-only branch",
            )
            .unwrap();
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let main_tip = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        source_repo.branch("feature", &main_tip, false).unwrap();
        source_repo.set_head("refs/heads/feature").unwrap();
        checkout_head_exact(&source_repo);
        let source_change = add_commit(&source_repo, "feature", &[("f.txt", "source")]);
        let dest_feature =
            add_independent_dest_commit_on(&dest_repo, dest_tip, "feature", ("f.txt", "dest"));
        let source_parent = source_repo.find_commit(source_change).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let marker_message = marker::build_message(
            "gitprism test: dest -> source",
            marker::Direction::DestToSource,
            "feature",
            dest_feature,
            "Gitprism-Dest-Commit",
            &[source_change],
            source_parent.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/feature"),
                &marker_signature,
                &marker_signature,
                &marker_message,
                &source_parent.tree().unwrap(),
                &[&source_parent],
            )
            .unwrap();
        checkout_head_exact(&source_repo);

        // Made unwritable so the real `git worktree add` subprocess fails
        // deterministically, before it ever touches the reserved worktree
        // path — a plain, recoverable failure (state-ref delete and
        // `remove_dir` both still succeed).
        let worktrees_dir = source_repo.path().join("worktrees");
        fs::create_dir(&worktrees_dir).unwrap();
        fs::set_permissions(&worktrees_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let config = write_config("unused", &dest_dir.path().display().to_string(), &[]);
        let result = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        );

        fs::set_permissions(&worktrees_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let error =
            result.expect_err("an unwritable `.git/worktrees` must fail `git worktree add`");
        let message = format!("{error:#}");
        assert!(
            message.contains("git worktree add failed"),
            "expected the worktree-add failure to remain the primary error, got: {message}"
        );
        assert!(
            !message.contains("recovery also failed"),
            "cleanup succeeded cleanly here and must not be wrapped as a recovery failure: {message}"
        );
    }

    #[test]
    fn source_to_dest_non_fast_forward_requires_restarting_resolution() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let source_change = add_commit(&source_repo, "main", &[("f.txt", "source")]);
        let dest_change = add_independent_dest_commit(&dest_repo, dest_tip, ("f.txt", "dest"));
        let source_parent = source_repo.find_commit(source_change).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let marker_message = marker::build_message(
            "gitprism test: dest -> source",
            marker::Direction::DestToSource,
            "main",
            dest_change,
            "Gitprism-Dest-Commit",
            &[source_change],
            source_parent.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/main"),
                &marker_signature,
                &marker_signature,
                &marker_message,
                &source_parent.tree().unwrap(),
                &[&source_parent],
            )
            .unwrap();
        checkout_head_exact(&source_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let first_error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::SourceToDest,
        )
        .expect_err("the independent same-file changes must conflict");
        let first_message = format!("{first_error:#}");
        let operation =
            find_source_to_dest_operation(&source_repo, "main", &marker::test_key())
                .unwrap_or_else(|lookup_error| {
                    panic!(
                        "run_with_direction's error was: {first_message}\nlooking up its operation ref failed: {lookup_error:#}"
                    )
                });
        let worktree_repo = Repository::open(&operation.worktree).unwrap();
        fs::write(operation.worktree.join("f.txt"), "human resolution").unwrap();
        let mut index = worktree_repo.index().unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();

        add_independent_dest_commit(&dest_repo, dest_change, ("race.txt", "dest moved"));
        let error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("a destination race must preserve the staged resolution");
        let message = format!("{error:#}");
        assert!(message.contains("copy or save the staged resolution"));
        assert!(!message.contains("--continue"));

        git::worktree_remove(source_dir.path(), &operation.worktree).unwrap();
        source_repo
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();
    }

    #[test]
    fn source_to_dest_resolution_refuses_to_start_on_a_pending_control_file_mismatch() {
        // Repository review F-03 / decisions/0037's addendum: `resolve`'s
        // source-to-dest path must refuse the whole resolve — pushing
        // nothing — the same way `sync` halts a branch whose replayed
        // commit carries a `.gitprismignore` differing from the pinned
        // policy, instead of pushing a clean prefix filtered only by the
        // pin and reopening decisions/0036/0037's disclosure path.
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);

        // Establishes a safe resume point beyond the graft — same shape as
        // `source_to_dest_non_fast_forward_requires_restarting_resolution`:
        // dest gained independent content, already reflected into source as
        // a `DestToSource` marker, so `start_source_to_dest` has a real
        // boundary to compute pending commits from.
        let source_change = add_commit(&source_repo, "main", &[("f.txt", "source")]);
        let dest_change = add_independent_dest_commit(&dest_repo, dest_tip, ("f.txt", "dest"));
        let source_parent = source_repo.find_commit(source_change).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let marker_message = marker::build_message(
            "gitprism sync: dest -> source",
            marker::Direction::DestToSource,
            "main",
            dest_change,
            "Gitprism-Dest-Commit",
            &[source_change],
            source_parent.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/main"),
                &marker_signature,
                &marker_signature,
                &marker_message,
                &source_parent.tree().unwrap(),
                &[&source_parent],
            )
            .unwrap();
        checkout_head_exact(&source_repo);

        // A pending commit that both sets a `.gitprismignore` diverging from
        // the pinned policy below and carries real, non-excluded content —
        // the same shape decisions/0037 warns about: a differing control
        // file alone is self-excluded and produces no dest-side change, so
        // the mismatch must be caught before any content-bearing commit
        // reaches dest, not only when the mismatched commit itself would.
        let mismatched_commit = add_commit(
            &source_repo,
            "main",
            &[(exclude::FILENAME, "*.log\n"), ("extra.txt", "hello")],
        );
        // A later pending commit that genuinely conflicts on dest — without
        // this, `start_source_to_dest` has nothing to resolve and bails
        // before ever reaching the push this test guards against.
        add_commit(&source_repo, "main", &[("f.txt", "source, again")]);

        // The deployed/pinned policy — what `resolve` actually reads off
        // disk — disagrees with what the pending commit above committed:
        // decisions/0037's "approved-but-not-yet-repinned" ambiguity.
        fs::write(source_dir.path().join(exclude::FILENAME), "*.secret\n").unwrap();

        let config = write_config("unused", &dest_dir.path().display().to_string(), &[]);

        let error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::SourceToDest,
        )
        .expect_err("a pending commit's differing .gitprismignore must refuse the whole resolve");
        let message = format!("{error:#}");
        assert!(
            message.contains(&mismatched_commit.to_string()),
            "message was: {message}"
        );
        assert!(
            message.contains("GITPRISM_POLICY_SHA256"),
            "message was: {message}"
        );
        assert!(
            message.contains(exclude::FILENAME),
            "message was: {message}"
        );

        let dest_main_after = dest_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();
        assert_eq!(
            dest_main_after, dest_change,
            "nothing must be pushed beyond dest's own independent commit when resolve's start \
             refuses on a policy mismatch"
        );
        assert!(
            find_source_to_dest_operation(&source_repo, "main", &marker::test_key()).is_err(),
            "a refused resolve must not leave an in-progress operation behind"
        );
    }

    #[test]
    fn run_rejects_a_sha256_repository() {
        let dir = tempdir().unwrap();
        crate::testutil::sha256_repo_with_a_commit(dir.path());

        let error = run(dir.path(), Path::new(".gitprism.toml"), "main", false)
            .expect_err("a SHA-256 repository must fail");
        let message = format!("{error:#}");
        assert!(
            message.contains("only supports SHA-1 repositories"),
            "expected the object-format error, got: {message}"
        );
    }

    #[test]
    fn run_reports_the_repository_error_for_a_wrong_cwd_not_the_state_key_error() {
        // F-14: repository discovery must run before state-key validation,
        // so a wrong cwd reports "not a git repository," never a state-key
        // complaint (the fixed test key from `FixedSecrets` can't itself fail
        // here, but the ordering this guards is the same either way — see
        // the F-14 report note in this commit).
        let dir = tempdir().unwrap();

        let error = run(dir.path(), Path::new(".gitprism.toml"), "main", false)
            .expect_err("running outside any git repository must fail");
        let message = format!("{error:#}");
        assert!(
            message.contains("must be run inside an existing git repository"),
            "expected the repository-discovery error, got: {message}"
        );
        assert!(
            !message.to_uppercase().contains("GITPRISM_STATE_KEY"),
            "the repository error must not be shadowed by a state-key complaint: {message}"
        );
    }

    // TEST-001 review fix (MEDIUM): the test above runs through `run` (the
    // `#[cfg(test)]` `FixedSecrets` shim), whose `state_key()` is
    // infallible — repository-discovery-before-key ordering can't
    // actually fail on the key there, so it proves nothing about
    // production's `run_with_direction` + `EnvSecrets` path. This
    // exercises that path directly, with both env vars unset, against a
    // directory that is not a git repository at all.
    #[test]
    fn run_with_direction_reports_the_repository_error_for_a_wrong_cwd_not_the_key_or_pin_error() {
        let _guard = crate::config::ENV_VAR_LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("GITPRISM_STATE_KEY");
            std::env::remove_var("GITPRISM_POLICY_SHA256");
        }

        let dir = tempdir().unwrap();

        let error = run_with_direction(
            dir.path(),
            Path::new(".gitprism.toml"),
            "main",
            false,
            Direction::DestToSource,
            &crate::commands::EnvSecrets,
        )
        .expect_err("running outside any git repository must fail");
        let message = format!("{error:#}");
        assert!(
            message.contains("must be run inside an existing git repository"),
            "expected the repository-discovery error, got: {message}"
        );
        assert!(
            !message.contains("GITPRISM_STATE_KEY") && !message.contains("GITPRISM_POLICY_SHA256"),
            "the repository error must not be shadowed by a key/pin complaint: {message}"
        );
    }

    // TEST-001: `resolve`'s own env-reading entry point (`run_with_direction`
    // with `EnvSecrets`) must actually enforce
    // `GITPRISM_STATE_KEY`/`GITPRISM_POLICY_SHA256`, refusing before any
    // fetch or ref mutation, in that order (resolve reads the key before
    // loading and verifying policy).

    #[test]
    fn run_refuses_without_a_state_key_env_var_and_leaves_no_side_effects() {
        let _guard = crate::config::ENV_VAR_LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("GITPRISM_STATE_KEY");
        }

        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // `source_grafted_onto` itself performs a real fetch while building
        // the graft — clear its FETCH_HEAD so the assertion below actually
        // proves this call made no fetch of its own, not just that the
        // fixture's own setup fetch survived.
        let _ = fs::remove_file(source_dir.path().join(".git/FETCH_HEAD"));
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);
        let expected_digest =
            crate::policy::hash_files(config.path(), &source_dir.path().join(exclude::FILENAME))
                .unwrap();
        unsafe {
            std::env::set_var("GITPRISM_POLICY_SHA256", &expected_digest);
        }

        let error = run_with_direction(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::DestToSource,
            &crate::commands::EnvSecrets,
        )
        .expect_err("an unset state key must refuse before any fetch or mutation");
        assert!(
            error.to_string().contains("GITPRISM_STATE_KEY"),
            "error must name the missing variable: {error}"
        );

        let dest_tip_after = dest_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();
        assert_eq!(dest_tip_after, dest_tip, "dest's refs must be unchanged");
        assert!(
            !source_dir.path().join(".git/FETCH_HEAD").exists(),
            "no fetch must have happened before the key check"
        );
        assert!(
            !source_dir.path().join(".git/gitprism.lock").exists(),
            "no operation lock must have been created before the key check"
        );

        unsafe {
            std::env::remove_var("GITPRISM_POLICY_SHA256");
        }
    }

    #[test]
    fn run_refuses_with_a_wrong_policy_digest_and_leaves_no_side_effects() {
        let _guard = crate::config::ENV_VAR_LOCK.lock().unwrap();

        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // `source_grafted_onto` itself performs a real fetch while building
        // the graft — clear its FETCH_HEAD so the assertion below actually
        // proves this call made no fetch of its own, not just that the
        // fixture's own setup fetch survived.
        let _ = fs::remove_file(source_dir.path().join(".git/FETCH_HEAD"));
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);
        unsafe {
            std::env::set_var(
                "GITPRISM_STATE_KEY",
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            );
            // Valid-looking (64 hex characters) but wrong.
            std::env::set_var("GITPRISM_POLICY_SHA256", "a".repeat(64));
        }

        let error = run_with_direction(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::DestToSource,
            &crate::commands::EnvSecrets,
        )
        .expect_err("a wrong policy digest must refuse before any fetch or mutation");
        assert!(
            error.to_string().contains("does not match"),
            "error must say the pin does not match: {error}"
        );

        let dest_tip_after = dest_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();
        assert_eq!(dest_tip_after, dest_tip, "dest's refs must be unchanged");
        assert!(
            !source_dir.path().join(".git/FETCH_HEAD").exists(),
            "no fetch must have happened before the policy check"
        );
        assert!(
            !source_dir.path().join(".git/gitprism.lock").exists(),
            "no operation lock must have been created before the policy check"
        );

        unsafe {
            std::env::remove_var("GITPRISM_STATE_KEY");
            std::env::remove_var("GITPRISM_POLICY_SHA256");
        }
    }

    #[test]
    fn run_succeeds_with_correct_state_key_and_policy_digest_env_vars() {
        let _guard = crate::config::ENV_VAR_LOCK.lock().unwrap();

        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // Source touches an unrelated file, so dest's independent commit
        // below cherry-picks cleanly, matching
        // `run_resolves_a_clean_pick_without_needing_a_human`'s fixture —
        // proving the env-reading path runs a resolution to completion, not
        // just past the secrets checks.
        add_commit(&source_repo, "main", &[("only-in-source.txt", "v1")]);
        let source_remote = bare_source_remote_seeded_at(
            &source_repo,
            "main",
            source_repo
                .find_branch("main", git2::BranchType::Local)
                .unwrap()
                .get()
                .peel_to_commit()
                .unwrap()
                .id(),
        );
        add_independent_dest_commit(&dest_repo, dest_tip, ("g.txt", "from dest"));

        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );
        let expected_digest =
            crate::policy::hash_files(config.path(), &source_dir.path().join(exclude::FILENAME))
                .unwrap();
        unsafe {
            std::env::set_var(
                "GITPRISM_STATE_KEY",
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            );
            std::env::set_var("GITPRISM_POLICY_SHA256", &expected_digest);
        }

        run_with_direction(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::DestToSource,
            &crate::commands::EnvSecrets,
        )
        .expect("correct env vars must let the real env-reading path run to completion");

        unsafe {
            std::env::remove_var("GITPRISM_STATE_KEY");
            std::env::remove_var("GITPRISM_POLICY_SHA256");
        }
    }

    // TEST-001 step 3: resolve's own precedence — a missing state key is
    // reported before a missing config file, since resolve reads the key
    // before loading and verifying policy.
    #[test]
    fn run_reports_a_missing_state_key_before_a_missing_config_file() {
        let _guard = crate::config::ENV_VAR_LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("GITPRISM_STATE_KEY");
            std::env::remove_var("GITPRISM_POLICY_SHA256");
        }

        let source_dir = tempdir().unwrap();
        Repository::init(source_dir.path()).unwrap();
        // No .gitprism.toml written at all.

        let error = run_with_direction(
            source_dir.path(),
            Path::new(crate::config::FILENAME),
            "main",
            false,
            Direction::DestToSource,
            &crate::commands::EnvSecrets,
        )
        .expect_err("a missing state key must refuse before the config file is ever read");
        let message = format!("{error:#}");
        assert!(
            message.contains("GITPRISM_STATE_KEY"),
            "expected the state-key error, got: {message}"
        );
        assert!(
            !message.contains("config"),
            "the state-key error must not be shadowed by a config-reading complaint: {message}"
        );
    }

    #[test]
    fn run_fails_loudly_for_an_unconfigured_branch() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);
        let source_dir = tempdir().unwrap();
        source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &[]);

        let err = run(source_dir.path(), config.path(), "no-such-branch", false)
            .expect_err("an unconfigured branch must not silently succeed");
        assert!(err.to_string().contains("no configured branch"));
    }

    #[test]
    fn run_fails_loudly_when_nothing_is_pending() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);
        let source_dir = tempdir().unwrap();
        source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let err = run(source_dir.path(), config.path(), "main", false)
            .expect_err("nothing pending must not silently succeed as a resolution");
        assert!(err.to_string().contains("nothing to resolve"));
    }

    #[test]
    fn run_resolves_a_real_conflict_end_to_end() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // Source independently changes f.txt...
        add_commit(&source_repo, "main", &[("f.txt", "from source")]);
        let source_remote = bare_source_remote_seeded_at(
            &source_repo,
            "main",
            source_repo
                .find_branch("main", git2::BranchType::Local)
                .unwrap()
                .get()
                .peel_to_commit()
                .unwrap()
                .id(),
        );
        // ...and dest independently changes the very same file/line.
        let dest_conflict_tip =
            add_independent_dest_commit(&dest_repo, dest_tip, ("f.txt", "from dest"));

        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );

        let err = run(source_dir.path(), config.path(), "main", false)
            .expect_err("a genuine conflict must not silently succeed");
        assert!(err.to_string().contains("hit a real conflict"));
        assert!(err.to_string().contains("--continue"));
        assert!(
            source_dir.path().join(".git/CHERRY_PICK_HEAD").exists(),
            "a real conflict must leave CHERRY_PICK_HEAD for ordinary git UX"
        );

        // The human resolves it and stages the result.
        std::fs::write(source_dir.path().join("f.txt"), "resolved by human").unwrap();
        let mut index = source_repo.index().unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();

        run(source_dir.path(), config.path(), "main", true)
            .expect("finishing a fully-resolved conflict should succeed");

        assert!(!source_dir.path().join(".git/CHERRY_PICK_HEAD").exists());

        let new_source_tip = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert_eq!(
            new_source_tip.committer().email().unwrap(),
            "gitprism@example.com",
            "the finished commit must carry gitprism's committer identity, not whatever resolved it locally"
        );
        assert_eq!(
            new_source_tip.author().name().unwrap(),
            "Dest Maintainer",
            "the finished commit must preserve the original dest commit's author"
        );
        assert!(
            new_source_tip
                .message()
                .unwrap()
                .contains(&format!("Gitprism-Dest-Commit: {dest_conflict_tip}"))
        );
        let tree = new_source_tip.tree().unwrap();
        let f = source_repo
            .find_blob(tree.get_name("f.txt").unwrap().id())
            .unwrap();
        assert_eq!(f.content(), b"resolved by human");

        // And it must actually have reached source's remote.
        let remote_repo = Repository::open(source_remote.path()).unwrap();
        let remote_tip = remote_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert_eq!(remote_tip.id(), new_source_tip.id());
    }

    #[test]
    fn run_resolves_a_conflict_to_an_empty_result_and_still_creates_a_marker_commit() {
        // A human is entitled to resolve a real conflict by keeping source's
        // existing content exactly, discarding dest's incoming change
        // outright — a legitimate resolution, not a mistake. Git's own
        // `--continue` refuses to finish that without `--allow-empty` (P1),
        // but gitprism must still produce a marker commit: skipping it would
        // leave the `Gitprism-Dest-Commit` resume trailer stuck on the older
        // dest oid forever (decisions/0003), permanently blocking this dest
        // commit — and anything after it — from ever being recognized as
        // accounted for.
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        add_commit(&source_repo, "main", &[("f.txt", "from source")]);
        let source_remote = bare_source_remote_seeded_at(
            &source_repo,
            "main",
            source_repo
                .find_branch("main", git2::BranchType::Local)
                .unwrap()
                .get()
                .peel_to_commit()
                .unwrap()
                .id(),
        );
        let dest_conflict_tip =
            add_independent_dest_commit(&dest_repo, dest_tip, ("f.txt", "from dest"));

        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );

        run(source_dir.path(), config.path(), "main", false)
            .expect_err("a genuine conflict must not silently succeed");

        // Resolve by keeping source's own content exactly — the merge nets
        // to no change at all versus source's current tip.
        std::fs::write(source_dir.path().join("f.txt"), "from source").unwrap();
        let mut index = source_repo.index().unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();

        run(source_dir.path(), config.path(), "main", true)
            .expect("resolving to an empty result must still finish and succeed");

        assert!(!source_dir.path().join(".git/CHERRY_PICK_HEAD").exists());

        let new_source_tip = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert!(
            new_source_tip
                .message()
                .unwrap()
                .contains(&format!("Gitprism-Dest-Commit: {dest_conflict_tip}")),
            "an empty-result resolution must still carry its own marker commit, or the resume trailer gets stuck"
        );
        assert_eq!(
            new_source_tip.committer().email().unwrap(),
            "gitprism@example.com"
        );
        let tree = new_source_tip.tree().unwrap();
        let f = source_repo
            .find_blob(tree.get_name("f.txt").unwrap().id())
            .unwrap();
        assert_eq!(f.content(), b"from source");

        let remote_repo = Repository::open(source_remote.path()).unwrap();
        let remote_tip = remote_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert_eq!(remote_tip.id(), new_source_tip.id());
    }

    #[test]
    fn run_continue_rejects_a_cherry_pick_gitprism_did_not_start() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // Source's own real change — cherry-picking a commit that also
        // touches f.txt onto this tip will conflict.
        add_commit(&source_repo, "main", &[("f.txt", "from source")]);
        let source_tip_before = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();
        let source_remote = bare_source_remote_seeded_at(&source_repo, "main", source_tip_before);

        // dest has a real, genuinely pending commit for this pair — the one
        // `gitprism resolve main` itself would pick.
        let _dest_pending_tip =
            add_independent_dest_commit(&dest_repo, dest_tip, ("g.txt", "from dest"));

        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );

        // A human starts a cherry-pick by hand — unrelated to this pair's
        // own pending dest commit entirely — and leaves it conflicted.
        let rogue = {
            let parent_commit = source_repo.find_commit(dest_tip).unwrap();
            let mut builder = source_repo
                .treebuilder(Some(&parent_commit.tree().unwrap()))
                .unwrap();
            let blob = source_repo.blob(b"rogue value").unwrap();
            builder
                .insert("f.txt", blob, git2::FileMode::Blob.into())
                .unwrap();
            let tree = source_repo.find_tree(builder.write().unwrap()).unwrap();
            let signature = git2::Signature::now("Someone Else", "someone@example.com").unwrap();
            source_repo
                .commit(
                    None,
                    &signature,
                    &signature,
                    "an unrelated manual change",
                    &tree,
                    &[&parent_commit],
                )
                .unwrap()
        };
        assert_eq!(
            git::cherry_pick(
                source_dir.path(),
                rogue,
                None,
                "gitprism",
                "gitprism@example.com",
            )
            .unwrap(),
            git::CherryPickOutcome::Conflict,
            "the rogue pick must actually conflict for this test to mean anything"
        );

        let err = run(source_dir.path(), config.path(), "main", true).expect_err(
            "continuing a cherry-pick gitprism itself never started must not silently succeed",
        );
        assert!(err.to_string().contains("doesn't look like a cherry-pick"));
    }

    #[test]
    fn run_continue_fails_loudly_when_nothing_is_in_progress() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);
        let source_dir = tempdir().unwrap();
        source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let err = run(source_dir.path(), config.path(), "main", true)
            .expect_err("--continue with nothing in progress must not silently succeed");
        assert!(err.to_string().contains("no cherry-pick in progress"));
    }

    #[test]
    fn run_resolves_a_clean_pick_without_needing_a_human() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        // Source touches an unrelated file, so dest's independent commit
        // below cherry-picks cleanly instead of conflicting.
        add_commit(&source_repo, "main", &[("only-in-source.txt", "v1")]);
        let source_remote = bare_source_remote_seeded_at(
            &source_repo,
            "main",
            source_repo
                .find_branch("main", git2::BranchType::Local)
                .unwrap()
                .get()
                .peel_to_commit()
                .unwrap()
                .id(),
        );
        let dest_conflict_tip =
            add_independent_dest_commit(&dest_repo, dest_tip, ("g.txt", "from dest"));

        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );

        run(source_dir.path(), config.path(), "main", false)
            .expect("a clean pick should be finished immediately, no --continue needed");

        assert!(!source_dir.path().join(".git/CHERRY_PICK_HEAD").exists());
        let new_source_tip = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert!(
            new_source_tip
                .message()
                .unwrap()
                .contains(&format!("Gitprism-Dest-Commit: {dest_conflict_tip}"))
        );
        assert_eq!(
            new_source_tip.committer().email().unwrap(),
            "gitprism@example.com"
        );
    }

    #[test]
    fn run_fails_loudly_when_the_source_branch_is_not_checked_out() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "1")]);
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        source_repo
            .set_head(&format!(
                "refs/heads/{}",
                "some-other-branch-that-does-not-even-exist-as-a-ref-target"
            ))
            .unwrap();
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let err = run(source_dir.path(), config.path(), "main", false).expect_err(
            "resolving while the wrong branch is checked out must not silently succeed",
        );
        assert!(err.to_string().contains("isn't checked out"));
    }

    #[test]
    fn source_to_dest_resolution_uses_filtered_worktree_and_preserves_dest_owned_excludes() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(
            dest_dir.path(),
            "main",
            &[
                ("f.txt", "base"),
                ("dest-owned.secret", "keep this"),
                (exclude::FILENAME, "dest-owned.secret\n"),
            ],
        );
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let source_change = add_commit(&source_repo, "main", &[("f.txt", "source")]);
        let dest_change = add_independent_dest_commit(&dest_repo, dest_tip, ("f.txt", "dest"));
        let source_parent = source_repo.find_commit(source_change).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let marker_message = marker::build_message(
            "gitprism sync: dest -> source",
            marker::Direction::DestToSource,
            "main",
            dest_change,
            "Gitprism-Dest-Commit",
            &[source_change],
            source_parent.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/main"),
                &marker_signature,
                &marker_signature,
                &marker_message,
                &source_parent.tree().unwrap(),
                &[&source_parent],
            )
            .unwrap();
        checkout_head_exact(&source_repo);
        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            false,
            Direction::SourceToDest,
        )
        .expect_err("the independent same-file changes must conflict");
        let message = format!("{error:#}");
        assert!(message.contains("source-to-dest"), "message was: {message}");
        assert!(message.contains("--continue"), "message was: {message}");

        let worktree = fs::read_dir(source_dir.path().join(".git/worktrees"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let linked_gitdir = PathBuf::from(
            fs::read_to_string(worktree.path().join("gitdir"))
                .unwrap()
                .trim(),
        );
        let worktree_path = linked_gitdir.parent().unwrap().to_path_buf();
        assert!(
            !worktree_path.join("dest-owned.secret").is_file()
                || fs::read_to_string(worktree_path.join("dest-owned.secret")).unwrap()
                    == "keep this"
        );

        let worktree_repo = Repository::open(&worktree_path).unwrap();
        let operation =
            find_source_to_dest_operation(&source_repo, "main", &marker::test_key()).unwrap();
        assert_eq!(
            worktree_repo.head().unwrap().peel_to_commit().unwrap().id(),
            operation.state_commit
        );
        assert!(worktree_repo.path().join("CHERRY_PICK_HEAD").exists());

        let linked_gitdir_path = worktree.path().join("gitdir");
        let original_linked_gitdir = fs::read(&linked_gitdir_path).unwrap();
        let outside = tempdir().unwrap();
        Repository::init(outside.path()).unwrap();
        let outside_sentinel = outside.path().join("sentinel");
        fs::write(&outside_sentinel, b"must remain untouched").unwrap();
        fs::write(
            &linked_gitdir_path,
            format!("{}\n", outside.path().join(".git").display()),
        )
        .unwrap();
        let tampered = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("a tampered linked-worktree locator must fail closed");
        assert!(format!("{tampered:#}").contains("not registered"));
        assert_eq!(
            fs::read(&outside_sentinel).unwrap(),
            b"must remain untouched"
        );
        fs::write(&linked_gitdir_path, original_linked_gitdir).unwrap();

        let worktree_git_path = worktree_path.join(".git");
        let original_worktree_git = fs::read(&worktree_git_path).unwrap();
        let outside_metadata = outside.path().join("metadata");
        fs::create_dir(&outside_metadata).unwrap();
        fs::write(
            &worktree_git_path,
            format!("gitdir: {}\n", outside_metadata.display()),
        )
        .unwrap();
        let dual_tampered = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("both linked-worktree pointers must be authenticated");
        assert!(format!("{dual_tampered:#}").contains("Git pointer"));
        assert_eq!(
            fs::read(&outside_sentinel).unwrap(),
            b"must remain untouched"
        );
        fs::write(&worktree_git_path, original_worktree_git).unwrap();

        fs::write(worktree_path.join("dest-owned.secret"), "human edit").unwrap();
        fs::write(worktree_path.join("f.txt"), "human resolution").unwrap();
        let mut index = worktree_repo.index().unwrap();
        index.add_path(Path::new("dest-owned.secret")).unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();

        let rejected = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("excluded resolution edits must not be silently discarded");
        assert!(format!("{rejected:#}").contains("excluded paths"));

        fs::remove_file(worktree_repo.path().join("CHERRY_PICK_HEAD")).unwrap();
        let missing_head = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("continuation without the operation marker must be rejected");
        assert!(format!("{missing_head:#}").contains("still be active"));
        write_source_to_dest_cherry_pick_head(&worktree_path, operation.cherry_pick).unwrap();

        let original_config = fs::read(config.path()).unwrap();
        let mut changed_config = original_config.clone();
        changed_config.extend_from_slice(b"\n# changed during resolution\n");
        fs::write(config.path(), changed_config).unwrap();
        let stale_policy = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect_err("continuation must reject a changed policy");
        assert!(format!("{stale_policy:#}").contains("different policy"));
        fs::write(config.path(), original_config).unwrap();

        fs::write(worktree_path.join("dest-owned.secret"), "keep this").unwrap();
        fs::write(worktree_path.join("f.txt"), "human resolution").unwrap();
        let mut index = worktree_repo.index().unwrap();
        index.add_path(Path::new("dest-owned.secret")).unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();

        run_with_direction_test(
            source_dir.path(),
            config.path(),
            "main",
            true,
            Direction::SourceToDest,
        )
        .expect("the staged human resolution should finish");
        assert!(
            !source_dir.path().join(".git/worktrees").exists()
                || fs::read_dir(source_dir.path().join(".git/worktrees"))
                    .unwrap()
                    .next()
                    .is_none()
        );

        let dest_tip = dest_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        let dest_tree = dest_tip.tree().unwrap();
        let secret = dest_tree.get_name("dest-owned.secret").unwrap();
        assert_eq!(
            dest_repo.find_blob(secret.id()).unwrap().content(),
            b"keep this"
        );
        let resolved = dest_tree.get_name("f.txt").unwrap();
        assert_eq!(
            dest_repo.find_blob(resolved.id()).unwrap().content(),
            b"human resolution"
        );
    }

    /// Whether any commit reachable from `branch`'s dest tip carries a
    /// `Gitprism-Source-Commit` trailer naming `needle` — used to check that
    /// a source commit was never replayed onto dest.
    fn dest_history_contains_source_commit(
        dest_repo: &Repository,
        branch: &str,
        needle: Oid,
    ) -> bool {
        let tip = dest_repo
            .find_branch(branch, git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        let mut walk = dest_repo.revwalk().unwrap();
        walk.push(tip.id()).unwrap();
        let trailer = format!("Gitprism-Source-Commit: {needle}");
        walk.filter_map(Result::ok).any(|oid| {
            dest_repo
                .find_commit(oid)
                .unwrap()
                .message()
                .unwrap_or("")
                .contains(&trailer)
        })
    }

    /// CODE-002 step 1 / ARCH-001 step 1's parity test. `main` round-trips a
    /// dest-native commit `d` into source as marker `m`
    /// (`Gitprism-Branch: main`); `feature` is cut from `main` right after
    /// `m`, so `m` sits in `feature`'s own first-parent history too —
    /// inherited from `main`, not `feature`'s own. `feature` then gains a
    /// source commit that conflicts with dest `feature`'s independent
    /// content, so both `sync` and `resolve` must hit a real source-to-dest
    /// conflict at the same commit. `resolve`'s own pending scan
    /// (`marker::verify`, branch-scoped) fails to recognize `m` as already
    /// accounted for once it's inherited onto `feature`, unlike sync's
    /// `loop_prevented` (`marker::verify_self`) — so today, `resolve`
    /// replays `m` as part of the clean prefix it pushes ahead of the
    /// conflict.
    #[test]
    fn resolve_selects_syncs_conflict_and_must_not_replay_a_sibling_branchs_dest_marker() {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let c0 = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", c0, &dest_repo);
        let graft = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();

        // d: a dest-native commit, independent of source, landing directly
        // on dest's main after the graft.
        let d = add_independent_dest_commit(&dest_repo, c0, ("dest-native.txt", "dest content"));

        // m: main round-trips d into source — a real content change (not a
        // no-op marker), so a merge that actually replays it is
        // distinguishable from one that correctly skips it.
        let mut builder = source_repo
            .treebuilder(Some(&graft.tree().unwrap()))
            .unwrap();
        let dest_native_blob = source_repo.blob(b"dest content").unwrap();
        builder
            .insert(
                "dest-native.txt",
                dest_native_blob,
                git2::FileMode::Blob.into(),
            )
            .unwrap();
        let m_tree = source_repo.find_tree(builder.write().unwrap()).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let m_message = marker::build_message(
            "gitprism sync: dest -> source",
            marker::Direction::DestToSource,
            "main",
            d,
            "Gitprism-Dest-Commit",
            &[graft.id()],
            m_tree.id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        let m = source_repo
            .commit(
                Some("refs/heads/main"),
                &marker_signature,
                &marker_signature,
                &m_message,
                &m_tree,
                &[&graft],
            )
            .unwrap();

        let m_commit = source_repo.find_commit(m).unwrap();
        source_repo.branch("feature", &m_commit, false).unwrap();
        source_repo.set_head("refs/heads/feature").unwrap();
        checkout_head_exact(&source_repo);
        let conflicting_source_commit =
            add_commit(&source_repo, "feature", &[("f.txt", "source content")]);

        // dest's own feature ref forks straight from c0 (never sees d), then
        // gains its own independent, conflicting change to f.txt.
        dest_repo
            .reference("refs/heads/feature", c0, true, "test mirror-only branch")
            .unwrap();
        let dest_feature_tip =
            add_independent_dest_commit_on(&dest_repo, c0, "feature", ("f.txt", "dest content"));

        // A per-branch boundary marker naming `dest_feature_tip` exactly —
        // the same synthetic-marker convention every other mirror-only-
        // branch test in this module uses to make an otherwise
        // gitprism-untouched dest ref recognized as safe to build on.
        let conflicting_commit = source_repo.find_commit(conflicting_source_commit).unwrap();
        let boundary_message = marker::build_message(
            "gitprism sync: dest -> source",
            marker::Direction::DestToSource,
            "feature",
            dest_feature_tip,
            "Gitprism-Dest-Commit",
            &[conflicting_source_commit],
            conflicting_commit.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/feature"),
                &marker_signature,
                &marker_signature,
                &boundary_message,
                &conflicting_commit.tree().unwrap(),
                &[&conflicting_commit],
            )
            .unwrap();
        checkout_head_exact(&source_repo);

        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);

        let sync_error = crate::commands::sync::run(source_dir.path(), config.path())
            .expect_err("feature's real conflict must halt sync");
        let sync_message = format!("{sync_error:#}");
        assert!(
            sync_message.contains(&conflicting_source_commit.to_string()),
            "sync's own error should name the conflicting commit: {sync_message}"
        );

        // Control: sync's own loop_prevented (marker::verify_self) already
        // correctly skips m here, so the later resolve-specific failure
        // isn't an artifact of a fixture that never lets sync build
        // anything either.
        assert!(
            !dest_history_contains_source_commit(&dest_repo, "feature", m),
            "sync must not replay m — a DestToSource marker inherited from main — as part of \
             the clean prefix it pushes ahead of the conflict"
        );

        let resolve_error = run_with_direction_test(
            source_dir.path(),
            config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("resolve must find the same conflict sync reported");
        let resolve_message = format!("{resolve_error:#}");

        let operation =
            find_source_to_dest_operation(&source_repo, "feature", &marker::test_key()).unwrap();
        git::worktree_remove(source_dir.path(), &operation.worktree).unwrap();
        source_repo
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();

        assert!(
            resolve_message.contains(&conflicting_source_commit.to_string()),
            "resolve must select the identical conflicting commit sync reported: {resolve_message}"
        );

        assert!(
            !dest_history_contains_source_commit(&dest_repo, "feature", m),
            "resolve must not replay m — a DestToSource marker inherited from main — as part of \
             the clean prefix it pushes ahead of the conflict"
        );
    }

    /// Builds a mirror-only `feature` with two commits that merge cleanly
    /// onto dest, then a third that conflicts — for comparing the clean
    /// prefix `sync` pushes against the one `resolve` pushes, starting from
    /// the identical pre-run state. Returns everything the caller needs to
    /// run either command and inspect dest's resulting `feature` history:
    /// the dest/source dirs and repos, the config, and dest `feature`'s tip
    /// before either command runs.
    fn feature_with_two_clean_commits_then_a_conflict() -> (
        tempfile::TempDir,
        Repository,
        tempfile::TempDir,
        Repository,
        tempfile::NamedTempFile,
        Oid,
    ) {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let c0 = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", c0, &dest_repo);
        let graft = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        source_repo.branch("feature", &graft, false).unwrap();
        drop(graft);
        source_repo.set_head("refs/heads/feature").unwrap();
        checkout_head_exact(&source_repo);

        add_commit(&source_repo, "feature", &[("a.txt", "1")]);
        add_commit(&source_repo, "feature", &[("b.txt", "1")]);
        let conflicting_source_commit =
            add_commit(&source_repo, "feature", &[("f.txt", "source content")]);

        dest_repo
            .reference("refs/heads/feature", c0, true, "test mirror-only branch")
            .unwrap();
        let dest_feature_before =
            add_independent_dest_commit_on(&dest_repo, c0, "feature", ("f.txt", "dest content"));

        // Same synthetic per-branch boundary marker as the test above, so
        // this otherwise gitprism-untouched dest ref is recognized as safe
        // to build on.
        let conflicting_commit = source_repo.find_commit(conflicting_source_commit).unwrap();
        let marker_signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let boundary_message = marker::build_message(
            "gitprism sync: dest -> source",
            marker::Direction::DestToSource,
            "feature",
            dest_feature_before,
            "Gitprism-Dest-Commit",
            &[conflicting_source_commit],
            conflicting_commit.tree_id(),
            &marker_signature,
            &marker_signature,
            &marker::test_key(),
        );
        source_repo
            .commit(
                Some("refs/heads/feature"),
                &marker_signature,
                &marker_signature,
                &boundary_message,
                &conflicting_commit.tree().unwrap(),
                &[&conflicting_commit],
            )
            .unwrap();
        drop(conflicting_commit);
        checkout_head_exact(&source_repo);

        let config = write_config("unused", &dest_dir.path().display().to_string(), &["main"]);
        (
            dest_dir,
            dest_repo,
            source_dir,
            source_repo,
            config,
            dest_feature_before,
        )
    }

    /// Every tree gitprism built on `branch` beyond `before`, oldest first —
    /// the content-addressed part of a dest commit, stable across two
    /// independently timestamped builds of "the same" chain (sync's own vs.
    /// resolve's — `build_dest_commit` stamps a fresh `Signature::now()`
    /// committer time each call, so the built commits' own oids necessarily
    /// differ between the two). Tree-level comparison only catches content
    /// drift — it does not catch a divergence in commit markers (direction,
    /// branch, `Gitprism-Source-Commit`) between the two builds, since those
    /// live in the commit message, not the tree.
    fn dest_tree_ids_beyond(dest_repo: &Repository, branch: &str, before: Oid) -> Vec<Oid> {
        let tip = dest_repo
            .find_branch(branch, git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        let mut walk = dest_repo.revwalk().unwrap();
        walk.push(tip.id()).unwrap();
        walk.hide(before).unwrap();
        walk.simplify_first_parent().unwrap();
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
            .unwrap();
        walk.filter_map(Result::ok)
            .map(|oid| dest_repo.find_commit(oid).unwrap().tree_id())
            .collect()
    }

    /// ARCH-001 step 1's second assertion set: with a clean prefix of two
    /// commits before the conflict, `resolve` must push exactly the dest
    /// commits `sync` would have built — compared as trees, since the two
    /// commands run at different times and therefore stamp different
    /// committer timestamps (see `dest_tree_ids_beyond`).
    #[test]
    fn resolve_pushes_the_same_clean_prefix_sync_would_have_built() {
        let (_dest_dir, dest_repo, source_dir, _source_repo, config, dest_feature_before) =
            feature_with_two_clean_commits_then_a_conflict();
        crate::commands::sync::run(source_dir.path(), config.path())
            .expect_err("feature's real conflict must still halt sync");
        let sync_prefix = dest_tree_ids_beyond(&dest_repo, "feature", dest_feature_before);
        assert_eq!(
            sync_prefix.len(),
            2,
            "sync should push exactly the two clean commits ahead of the conflict"
        );

        let (_dest_dir2, dest_repo2, source_dir2, source_repo2, config2, dest_feature_before2) =
            feature_with_two_clean_commits_then_a_conflict();
        run_with_direction_test(
            source_dir2.path(),
            config2.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("feature's real conflict must still halt resolve");
        let resolve_prefix = dest_tree_ids_beyond(&dest_repo2, "feature", dest_feature_before2);

        assert_eq!(
            resolve_prefix, sync_prefix,
            "resolve must push exactly the dest commits sync would have built for the same clean prefix"
        );

        let operation =
            find_source_to_dest_operation(&source_repo2, "feature", &marker::test_key()).unwrap();
        git::worktree_remove(source_dir2.path(), &operation.worktree).unwrap();
        source_repo2
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();
    }

    /// decisions/0048's own scenario 1 (see `sync::tests::dest_to_source`'s
    /// `mirror_only_branch_later_added_to_config_branches_only_reflects_dest_native_commits`,
    /// the review's adopted repro), exercised through `gitprism resolve`'s
    /// dest→source path instead of `sync` — resolve and sync must never
    /// disagree about which dest commit is next (decisions/0008). Before the
    /// fix, `resolve`'s own `pending_dest_commits` call picks up main's own
    /// already-mirrored commit as the phantom first pending commit and hits
    /// the identical same-line conflict CODE-001 reports; the fix requires
    /// no change to `resolve` itself.
    #[test]
    fn resolve_dest_to_source_selects_the_customer_commit_not_a_mirrored_commit_after_a_branch_is_promoted()
     {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let d0 = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("shared.txt", "v1\n")]);

        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", d0, &dest_repo);
        let graft = source_repo
            .find_branch("main", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();
        let source_remote = bare_source_remote_seeded_at(&source_repo, "main", graft);

        // Two source commits on main touching the same line.
        add_commit(&source_repo, "main", &[("shared.txt", "v2\n")]);
        let s2 = add_commit(&source_repo, "main", &[("shared.txt", "v3\n")]);

        let config_main_only = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );
        crate::commands::sync::run(source_dir.path(), config_main_only.path()).expect("first sync");

        // Cut a release branch from main AFTER setup; mirror it (mirror-only).
        source_repo
            .branch("release", &source_repo.find_commit(s2).unwrap(), false)
            .unwrap();
        crate::commands::sync::run(source_dir.path(), config_main_only.path())
            .expect("second sync mirrors release");
        let dest_release_tip = dest_repo
            .find_branch("release", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();

        // Customer merges a PR into dest's release.
        let c = add_independent_dest_commit_on(
            &dest_repo,
            dest_release_tip,
            "release",
            ("customer.txt", "customer\n"),
        );

        // Seed source's remote with release, then promote release to
        // round-tripped.
        git::push(
            source_repo.workdir().unwrap(),
            &source_remote.path().display().to_string(),
            s2,
            "release",
            PushMode::FastForwardOnly,
        )
        .unwrap();
        let config_both = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main", "release"],
        );

        source_repo.set_head("refs/heads/release").unwrap();
        checkout_head_exact(&source_repo);

        run(source_dir.path(), config_both.path(), "release", false).expect(
            "resolve must pick up the customer's commit cleanly, not a phantom conflict on main's \
             own mirrored history",
        );

        let source_remote_repo = Repository::open(source_remote.path()).unwrap();
        let release_tip = source_remote_repo
            .find_branch("release", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap();
        assert!(
            release_tip
                .message()
                .unwrap()
                .contains(&format!("Gitprism-Dest-Commit: {c}")),
            "resolve must select the customer's own dest commit as the pending one, not a \
             mirrored commit"
        );
        let mut revwalk = source_remote_repo.revwalk().unwrap();
        revwalk.push(release_tip.id()).unwrap();
        revwalk.hide(s2).unwrap();
        assert_eq!(
            revwalk.count(),
            1,
            "only the customer's commit should be reflected into source's release"
        );
    }

    // decisions/0052 Step 7/9: reuse followed by a real conflict, and
    // resolve's start/finish checks against shared projections.

    fn tip_of(repo: &Repository, branch: &str) -> Oid {
        repo.find_branch(branch, git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id()
    }

    fn tree_plus(repo: &Repository, base: Oid, name: &str, body: &str) -> Oid {
        let base_tree = repo.find_commit(base).unwrap().tree().unwrap();
        let mut builder = repo.treebuilder(Some(&base_tree)).unwrap();
        let blob = repo.blob(body.as_bytes()).unwrap();
        builder
            .insert(name, blob, git2::FileMode::Blob.into())
            .unwrap();
        builder.write().unwrap()
    }

    /// A gitprism SourceToDest commit written straight into `repo`.
    fn mirror_commit(
        repo: &Repository,
        parent: Oid,
        tree: Oid,
        branch: &str,
        counterpart: Oid,
    ) -> Oid {
        let signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
        let message = marker::build_message(
            "mirrored",
            marker::Direction::SourceToDest,
            branch,
            counterpart,
            "Gitprism-Source-Commit",
            &[parent],
            tree,
            &signature,
            &signature,
            &marker::test_key(),
        );
        repo.commit(
            None,
            &signature,
            &signature,
            &message,
            &repo.find_tree(tree).unwrap(),
            &[&repo.find_commit(parent).unwrap()],
        )
        .unwrap()
    }

    struct ReuseConflict {
        _dest_dir: tempfile::TempDir,
        dest_repo: Repository,
        source_dir: tempfile::TempDir,
        source_repo: Repository,
        _source_remote: tempfile::TempDir,
        config: tempfile::NamedTempFile,
        /// main's projection of `shared`, reused by feature.
        projection: Oid,
        shared: Oid,
        conflicting: Oid,
    }

    /// main has mirrored s0, feature has its 0044 marker. Dest-native Q sets
    /// f.txt to "dest"; main imported it as N with f.txt "resolved", then
    /// mirrored s2 on top of Q. feature catches up to s2 and adds a commit
    /// changing f.txt, which conflicts once reused onto main's projection.
    fn reuse_then_conflict() -> ReuseConflict {
        reuse_then_conflict_shaped(false)
    }

    /// `feature_on_graft`: feature is created at the graft, so its dest tip
    /// is the shared base itself and reuse is a fast-forward rather than a
    /// bridge.
    fn reuse_then_conflict_shaped(feature_on_graft: bool) -> ReuseConflict {
        let dest_dir = tempdir().unwrap();
        let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
        let dest_tip = bare_repo_with_a_commit_on(dest_dir.path(), "main", &[("f.txt", "base")]);
        let source_dir = tempdir().unwrap();
        let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
        let graft = tip_of(&source_repo, "main");
        let source_remote = bare_source_remote_seeded_at(&source_repo, "main", graft);
        let config = write_config(
            &source_remote.path().display().to_string(),
            &dest_dir.path().display().to_string(),
            &["main"],
        );

        let s0 = if feature_on_graft {
            graft
        } else {
            let s0 = add_commit(&source_repo, "main", &[("s0.txt", "s0")]);
            crate::commands::sync::run(source_dir.path(), config.path()).unwrap();
            s0
        };
        source_repo
            .branch("feature", &source_repo.find_commit(s0).unwrap(), false)
            .unwrap();
        crate::commands::sync::run(source_dir.path(), config.path()).unwrap();

        let q =
            add_independent_dest_commit(&dest_repo, tip_of(&dest_repo, "main"), ("f.txt", "dest"));
        let n = {
            let tree = tree_plus(&source_repo, s0, "f.txt", "resolved");
            let signature = Signature::now("gitprism", "gitprism@example.com").unwrap();
            let message = marker::build_message(
                "gitprism sync: dest -> source",
                marker::Direction::DestToSource,
                "main",
                q,
                "Gitprism-Dest-Commit",
                &[s0],
                tree,
                &signature,
                &signature,
                &marker::test_key(),
            );
            source_repo
                .commit(
                    Some("refs/heads/main"),
                    &signature,
                    &signature,
                    &message,
                    &source_repo.find_tree(tree).unwrap(),
                    &[&source_repo.find_commit(s0).unwrap()],
                )
                .unwrap()
        };
        let _ = n;
        checkout_head_exact(&source_repo);
        let shared = add_commit(&source_repo, "main", &[("s2.txt", "s2")]);
        let projection = mirror_commit(
            &dest_repo,
            q,
            tree_plus(&dest_repo, q, "s2.txt", "s2"),
            "main",
            shared,
        );
        dest_repo
            .reference("refs/heads/main", projection, true, "main mirrors s2")
            .unwrap();

        source_repo
            .branch("feature", &source_repo.find_commit(shared).unwrap(), true)
            .unwrap();
        source_repo.set_head("refs/heads/feature").unwrap();
        checkout_head_exact(&source_repo);
        let conflicting = add_commit(&source_repo, "feature", &[("f.txt", "source")]);

        ReuseConflict {
            _dest_dir: dest_dir,
            dest_repo,
            source_dir,
            source_repo,
            _source_remote: source_remote,
            config,
            projection,
            shared,
            conflicting,
        }
    }

    fn counterpart_of(repo: &Repository, dest_commit: Oid) -> Oid {
        marker::verify_self(
            &repo.find_commit(dest_commit).unwrap(),
            &[marker::Direction::SourceToDest],
            None,
            &marker::test_key(),
        )
        .unwrap()
        .counterpart
    }

    fn start_feature_resolution(fx: &ReuseConflict) -> SourceToDestOperation {
        let error = run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("the conflict must open a resolution");
        assert!(format!("{error:#}").contains("--continue"), "{error:#}");
        let operation =
            find_source_to_dest_operation(&fx.source_repo, "feature", &marker::test_key()).unwrap();
        assert_eq!(operation.source_commit, fx.conflicting);
        operation
    }

    fn stage_resolution(operation: &SourceToDestOperation) {
        let worktree_repo = Repository::open(&operation.worktree).unwrap();
        fs::write(operation.worktree.join("f.txt"), "human resolution").unwrap();
        let mut index = worktree_repo.index().unwrap();
        index.add_path(Path::new("f.txt")).unwrap();
        index.write().unwrap();
    }

    fn sync_publishes_the_bridge_then_conflicts(fx: &ReuseConflict) -> Oid {
        let error = crate::commands::sync::run(fx.source_dir.path(), fx.config.path())
            .expect_err("feature's suffix commit must conflict");
        assert!(
            format!("{error:#}").contains(&fx.conflicting.to_string()),
            "{error:#}"
        );
        let bridge = tip_of(&fx.dest_repo, "feature");
        let bridge_commit = fx.dest_repo.find_commit(bridge).unwrap();
        assert_eq!(
            bridge_commit.parent_count(),
            2,
            "the bridge is pushed before the conflict"
        );
        assert_eq!(bridge_commit.parent_id(1).unwrap(), fx.projection);
        assert_eq!(
            counterpart_of(&fx.dest_repo, bridge),
            fx.shared,
            "the accounting prefix names the shared commit, never the conflicted one"
        );
        bridge
    }

    #[test]
    fn a_conflict_after_reuse_publishes_the_bridge_and_resolve_continues_from_it() {
        let fx = reuse_then_conflict();
        let bridge = sync_publishes_the_bridge_then_conflicts(&fx);

        let operation = start_feature_resolution(&fx);
        stage_resolution(&operation);
        run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect("the resolution must push");

        let resolved = fx
            .dest_repo
            .find_commit(tip_of(&fx.dest_repo, "feature"))
            .unwrap();
        assert_eq!(resolved.parent_id(0).unwrap(), bridge);
        assert_eq!(counterpart_of(&fx.dest_repo, resolved.id()), fx.conflicting);
    }

    /// decisions/0053: feature configured, its dest ref deleted, and
    /// `--recreate-dest feature` conflicts on the q-bearing projection.
    /// With `clean_prefix`, a clean commit precedes the conflicting one.
    /// Returns the config, the conflicting commit and the expected
    /// counterpart of the pushed prefix tip.
    fn recreate_then_conflict(
        fx: &ReuseConflict,
        clean_prefix: bool,
    ) -> (tempfile::NamedTempFile, Oid, Oid) {
        let (conflicting, prefix_source) = if clean_prefix {
            fx.source_repo
                .reference("refs/heads/feature", fx.shared, true, "drop the conflict")
                .unwrap();
            checkout_head_exact(&fx.source_repo);
            let clean = add_commit(&fx.source_repo, "feature", &[("clean.txt", "clean")]);
            let conflicting = add_commit(&fx.source_repo, "feature", &[("f.txt", "source")]);
            (conflicting, clean)
        } else {
            (fx.conflicting, fx.shared)
        };
        let config = write_config(
            &fx._source_remote.path().display().to_string(),
            &fx._dest_dir.path().display().to_string(),
            &["main", "feature"],
        );
        fx.dest_repo
            .find_reference("refs/heads/feature")
            .unwrap()
            .delete()
            .unwrap();

        let error = crate::commands::sync::run_recreating(
            fx.source_dir.path(),
            config.path(),
            &["feature"],
        )
        .expect_err("the recreated branch's replay must conflict");
        assert!(
            format!("{error:#}").contains(&conflicting.to_string()),
            "{error:#}"
        );
        (config, conflicting, prefix_source)
    }

    fn recreation_conflict_resolves(clean_prefix: bool) {
        let fx = reuse_then_conflict();
        let (config, conflicting, prefix_source) = recreate_then_conflict(&fx, clean_prefix);
        let prefix = tip_of(&fx.dest_repo, "feature");
        assert_eq!(
            counterpart_of(&fx.dest_repo, prefix),
            prefix_source,
            "the pushed prefix never names the conflicted commit"
        );
        assert!(
            fx.dest_repo
                .graph_descendant_of(prefix, fx.projection)
                .unwrap()
        );

        let error = run_with_direction_test(
            fx.source_dir.path(),
            config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("the conflict must open a resolution");
        assert!(format!("{error:#}").contains("--continue"), "{error:#}");
        let operation =
            find_source_to_dest_operation(&fx.source_repo, "feature", &marker::test_key()).unwrap();
        assert_eq!(operation.source_commit, conflicting);
        stage_resolution(&operation);
        run_with_direction_test(
            fx.source_dir.path(),
            config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect("the resolution must push");

        let resolved = fx
            .dest_repo
            .find_commit(tip_of(&fx.dest_repo, "feature"))
            .unwrap();
        assert_eq!(resolved.parent_id(0).unwrap(), prefix);
        assert_eq!(counterpart_of(&fx.dest_repo, resolved.id()), conflicting);
    }

    #[test]
    fn a_recreation_conflicting_on_its_first_commit_names_the_anchor_and_resolves() {
        recreation_conflict_resolves(false);
    }

    #[test]
    fn a_recreation_conflicting_after_a_clean_prefix_names_that_prefix_and_resolves() {
        recreation_conflict_resolves(true);
    }

    #[test]
    fn resolve_finish_refuses_a_commit_another_branch_projected_meanwhile_and_keeps_the_work() {
        let fx = reuse_then_conflict();
        let bridge = sync_publishes_the_bridge_then_conflicts(&fx);
        let operation = start_feature_resolution(&fx);
        stage_resolution(&operation);

        // Another branch publishes its own projection of the conflicted commit.
        fx.source_repo
            .branch(
                "other",
                &fx.source_repo.find_commit(fx.conflicting).unwrap(),
                false,
            )
            .unwrap();
        let elsewhere = mirror_commit(
            &fx.dest_repo,
            fx.projection,
            tree_plus(&fx.dest_repo, fx.projection, "f.txt", "theirs"),
            "other",
            fx.conflicting,
        );
        fx.dest_repo
            .reference("refs/heads/other", elsewhere, true, "other projects it")
            .unwrap();

        let error = run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect_err("a noncontained projection must refuse the finish");
        let message = format!("{error:#}");
        assert!(message.contains("second, incomparable copy"), "{message}");
        assert!(message.contains("gitprism sync"), "{message}");
        assert_eq!(
            tip_of(&fx.dest_repo, "feature"),
            bridge,
            "nothing is pushed"
        );
        assert!(operation.worktree.exists(), "the worktree is kept");
        let kept = find_source_to_dest_operation(&fx.source_repo, "feature", &marker::test_key())
            .expect("the operation state is kept");
        assert_eq!(kept.source_commit, fx.conflicting);
        let staged = fs::read_to_string(operation.worktree.join("f.txt")).unwrap();
        assert_eq!(staged, "human resolution", "the operator's edit is kept");

        git::worktree_remove(fx.source_dir.path(), &operation.worktree).unwrap();
        fx.source_repo
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();
    }

    #[test]
    fn resolve_finish_allows_a_projection_already_contained_in_its_dest_base() {
        let fx = reuse_then_conflict();
        let bridge = sync_publishes_the_bridge_then_conflicts(&fx);
        let operation = start_feature_resolution(&fx);
        stage_resolution(&operation);

        // An alias naming the conflicted commit, sitting on feature's own
        // dest base: it canonicalizes to the base itself.
        fx.source_repo
            .branch(
                "other",
                &fx.source_repo.find_commit(fx.conflicting).unwrap(),
                false,
            )
            .unwrap();
        let bridge_tree = fx.dest_repo.find_commit(bridge).unwrap().tree_id();
        let alias = mirror_commit(&fx.dest_repo, bridge, bridge_tree, "other", fx.conflicting);
        fx.dest_repo
            .reference(
                "refs/heads/other",
                alias,
                true,
                "an alias on feature's base",
            )
            .unwrap();

        run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect("a mapping contained in the dest base doesn't block the finish");
        let resolved = fx
            .dest_repo
            .find_commit(tip_of(&fx.dest_repo, "feature"))
            .unwrap();
        assert_eq!(resolved.parent_id(0).unwrap(), bridge);
    }

    #[test]
    fn resolve_start_refuses_commits_sync_would_reuse() {
        let fx = reuse_then_conflict();
        // No sync yet: feature's pending range holds main's reusable s2.
        let error = run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("resolve must not replay a commit sync would reuse");
        let message = format!("{error:#}");
        assert!(message.contains("run `gitprism sync`"), "{message}");
        assert!(
            find_source_to_dest_operation(&fx.source_repo, "feature", &marker::test_key()).is_err(),
            "no operation is opened"
        );
    }

    #[test]
    fn resolve_start_reports_the_mapping_diagnostic_when_reuse_must_halt() {
        let fx = reuse_then_conflict();
        // A second, incomparable projection of s2 makes its mapping
        // contradictory.
        fx.source_repo
            .branch(
                "other",
                &fx.source_repo.find_commit(fx.shared).unwrap(),
                false,
            )
            .unwrap();
        let q = fx
            .dest_repo
            .find_commit(fx.projection)
            .unwrap()
            .parent_id(0)
            .unwrap();
        let d_s0 = fx.dest_repo.find_commit(q).unwrap().parent_id(0).unwrap();
        let rival = mirror_commit(
            &fx.dest_repo,
            d_s0,
            tree_plus(&fx.dest_repo, d_s0, "s2.txt", "s2"),
            "other",
            fx.shared,
        );
        fx.dest_repo
            .reference("refs/heads/other", rival, true, "a rival projection")
            .unwrap();

        let error = run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            false,
            Direction::SourceToDest,
        )
        .expect_err("a contradictory mapping must refuse the start");
        let message = format!("{error:#}");
        assert!(message.contains("contradictory"), "{message}");
        assert!(!message.contains("run `gitprism sync`"), "{message}");
    }

    #[test]
    fn a_conflict_after_a_fast_forward_reuse_publishes_an_alias_naming_the_shared_commit() {
        let fx = reuse_then_conflict_shaped(true);
        let error = crate::commands::sync::run(fx.source_dir.path(), fx.config.path())
            .expect_err("feature's suffix commit must conflict");
        assert!(
            format!("{error:#}").contains(&fx.conflicting.to_string()),
            "{error:#}"
        );
        let alias = tip_of(&fx.dest_repo, "feature");
        let alias_commit = fx.dest_repo.find_commit(alias).unwrap();
        assert_eq!(
            alias_commit.parent_count(),
            1,
            "a fast-forward needs no bridge"
        );
        assert_eq!(
            alias_commit.parent_id(0).unwrap(),
            fx.projection,
            "the clean prefix is published before the conflict"
        );
        assert_eq!(
            alias_commit.tree_id(),
            fx.dest_repo.find_commit(fx.projection).unwrap().tree_id()
        );
        assert_eq!(
            counterpart_of(&fx.dest_repo, alias),
            fx.shared,
            "the alias names the shared commit, never the conflicted source tip"
        );

        let operation = start_feature_resolution(&fx);
        stage_resolution(&operation);
        run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect("the resolution must push");
        let resolved = fx
            .dest_repo
            .find_commit(tip_of(&fx.dest_repo, "feature"))
            .unwrap();
        assert_eq!(resolved.parent_id(0).unwrap(), alias);
        assert_eq!(counterpart_of(&fx.dest_repo, resolved.id()), fx.conflicting);
    }

    #[test]
    fn resolve_finish_refuses_a_contradictory_mapping_and_keeps_the_work() {
        let fx = reuse_then_conflict();
        let bridge = sync_publishes_the_bridge_then_conflicts(&fx);
        let operation = start_feature_resolution(&fx);
        stage_resolution(&operation);

        // Two other branches publish incomparable projections of the
        // conflicted commit.
        let q = fx
            .dest_repo
            .find_commit(fx.projection)
            .unwrap()
            .parent_id(0)
            .unwrap();
        for (branch, parent) in [("other-a", fx.projection), ("other-b", q)] {
            fx.source_repo
                .branch(
                    branch,
                    &fx.source_repo.find_commit(fx.conflicting).unwrap(),
                    false,
                )
                .unwrap();
            let projection = mirror_commit(
                &fx.dest_repo,
                parent,
                tree_plus(&fx.dest_repo, parent, "f.txt", branch),
                branch,
                fx.conflicting,
            );
            fx.dest_repo
                .reference(&format!("refs/heads/{branch}"), projection, true, "rival")
                .unwrap();
        }

        let error = run_with_direction_test(
            fx.source_dir.path(),
            fx.config.path(),
            "feature",
            true,
            Direction::SourceToDest,
        )
        .expect_err("a contradictory mapping must refuse the finish");
        let message = format!("{error:#}");
        assert!(message.contains("contradictory"), "{message}");
        assert_eq!(
            tip_of(&fx.dest_repo, "feature"),
            bridge,
            "nothing is pushed"
        );
        assert!(operation.worktree.exists(), "the worktree is kept");
        find_source_to_dest_operation(&fx.source_repo, "feature", &marker::test_key())
            .expect("the operation state is kept");
        let staged = fs::read_to_string(operation.worktree.join("f.txt")).unwrap();
        assert_eq!(staged, "human resolution", "the operator's edit is kept");

        git::worktree_remove(fx.source_dir.path(), &operation.worktree).unwrap();
        fx.source_repo
            .find_reference(&operation.refname)
            .unwrap()
            .delete()
            .unwrap();
    }
}
