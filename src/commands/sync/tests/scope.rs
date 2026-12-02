//! decisions/0054: `sync --mirror <branch>` / `--no-mirror` scope a run's
//! source→dest work for mirror-only branches.

use super::*;

fn branch_tip(repo: &Repository, branch: &str) -> Oid {
    repo.find_branch(branch, git2::BranchType::Local)
        .unwrap()
        .get()
        .peel_to_commit()
        .unwrap()
        .id()
}

fn dest_ref(repo: &Repository, branch: &str) -> Option<Oid> {
    repo.find_reference(&format!("refs/heads/{branch}"))
        .ok()
        .and_then(|reference| reference.target())
}

fn only(branches: &[&str]) -> MirrorScope {
    MirrorScope::Only(branches.iter().map(|branch| (*branch).to_owned()).collect())
}

fn has_file(repo: &Repository, commit: Oid, name: &str) -> bool {
    repo.find_commit(commit)
        .unwrap()
        .tree()
        .unwrap()
        .get_name(name)
        .is_some()
}

fn own_marker_counterpart(repo: &Repository, commit: Oid, branch: &str) -> Option<Oid> {
    marker::verify(
        &repo.find_commit(commit).unwrap(),
        branch,
        &[MarkerDirection::SourceToDest],
        None,
        &marker::test_key(),
    )
}

/// Configured `main` mirrors `s0`; no mirror-only branch exists yet.
struct Scoped {
    dest_dir: tempfile::TempDir,
    dest_repo: Repository,
    source_dir: tempfile::TempDir,
    source_repo: Repository,
    source_remote: tempfile::TempDir,
    config: NamedTempFile,
    s0: Oid,
}

fn scoped_fixture() -> Scoped {
    let dest_dir = tempdir().unwrap();
    let dest_repo = Repository::init_bare(dest_dir.path()).unwrap();
    let dest_tip = bare_repo_with_a_commit_on(
        dest_dir.path(),
        "main",
        &[("shared.txt", "v1"), (exclude::FILENAME, "secret.txt\n")],
    );
    let source_dir = tempdir().unwrap();
    let source_repo = source_grafted_onto(source_dir.path(), "main", dest_tip, &dest_repo);
    let graft = branch_tip(&source_repo, "main");
    let source_remote = bare_source_remote_seeded_at(&source_repo, "main", graft);
    let config = write_config(
        &source_remote.path().display().to_string(),
        &dest_dir.path().display().to_string(),
        &["main"],
    );
    let s0 = add_commit(&source_repo, "main", &[("s0.txt", "s0\n")]);
    run(source_dir.path(), config.path()).expect("main must mirror s0");
    Scoped {
        dest_dir,
        dest_repo,
        source_dir,
        source_repo,
        source_remote,
        config,
        s0,
    }
}

impl Scoped {
    fn branch_with_commit(&self, branch: &str, from: Oid, file: &str) -> Oid {
        self.source_repo
            .branch(branch, &self.source_repo.find_commit(from).unwrap(), false)
            .unwrap();
        add_commit(&self.source_repo, branch, &[(file, "x\n")])
    }

    fn sync(&self, scope: MirrorScope) -> Result<()> {
        run_scoped(self.source_dir.path(), self.config.path(), scope)
    }
}

#[test]
fn invalid_mirror_values_are_rejected_before_the_dest_is_contacted() {
    let fx = scoped_fixture();
    let unreachable_dest = fx.dest_dir.path().join("missing");
    let config = write_config(
        &fx.source_remote.path().display().to_string(),
        &unreachable_dest.display().to_string(),
        &["main"],
    );
    for name in ["bad..name", ""] {
        let error = run_scoped(fx.source_dir.path(), config.path(), only(&[name]))
            .expect_err("an invalid --mirror value is a usage error");
        let message = format!("{error:#}");
        assert!(
            message.contains("--mirror") && !message.contains("missing"),
            "{name:?} must be rejected before the dest is contacted: {message}"
        );
    }
}

#[test]
fn only_named_mirror_only_branches_are_pushed() {
    let fx = scoped_fixture();
    fx.branch_with_commit("b", fx.s0, "b1.txt");
    fx.sync(MirrorScope::All).unwrap();
    let dest_b = dest_ref(&fx.dest_repo, "b").expect("b mirrored by a bare run");
    add_commit(&fx.source_repo, "b", &[("b2.txt", "b2\n")]);
    fx.branch_with_commit("a", fx.s0, "a1.txt");

    fx.sync(only(&["a"])).unwrap();

    let dest_a = dest_ref(&fx.dest_repo, "a").expect("a is in scope");
    assert!(has_file(&fx.dest_repo, dest_a, "a1.txt"));
    assert_eq!(
        dest_ref(&fx.dest_repo, "b"),
        Some(dest_b),
        "b is out of scope"
    );
}

#[test]
fn a_mirror_only_branch_deleted_on_dest_is_recreated_only_by_a_run_scoped_to_it() {
    let fx = scoped_fixture();
    fx.branch_with_commit("feature", fx.s0, "feature.txt");
    fx.sync(MirrorScope::All).unwrap();
    fx.dest_repo
        .find_reference("refs/heads/feature")
        .unwrap()
        .delete()
        .unwrap();
    fx.branch_with_commit("other", fx.s0, "other.txt");

    fx.sync(only(&["other"])).unwrap();
    assert!(dest_ref(&fx.dest_repo, "other").is_some());
    assert_eq!(dest_ref(&fx.dest_repo, "feature"), None);

    fx.sync(MirrorScope::None).unwrap();
    assert_eq!(dest_ref(&fx.dest_repo, "feature"), None);

    fx.sync(only(&["feature"])).unwrap();
    let recreated = dest_ref(&fx.dest_repo, "feature").expect("an explicit scope recreates it");
    assert!(has_file(&fx.dest_repo, recreated, "feature.txt"));
}

fn configured_branch_syncs_both_directions_under(scope: MirrorScope) {
    let fx = scoped_fixture();
    fx.branch_with_commit("side", fx.s0, "side.txt");
    add_commit(&fx.source_repo, "main", &[("from-source.txt", "s\n")]);
    let dest_main = dest_ref(&fx.dest_repo, "main").unwrap();
    add_independent_dest_commit_on(
        &fx.dest_repo,
        "main",
        dest_main,
        ("from-dest.txt", "d\n"),
        "dest native",
    );

    fx.sync(scope).unwrap();

    assert!(has_file(
        &fx.source_repo,
        branch_tip(&fx.source_repo, "main"),
        "from-dest.txt"
    ));
    let dest_main = dest_ref(&fx.dest_repo, "main").unwrap();
    assert!(has_file(&fx.dest_repo, dest_main, "from-source.txt"));
    assert!(has_file(&fx.dest_repo, dest_main, "from-dest.txt"));
    assert_eq!(
        dest_ref(&fx.dest_repo, "side"),
        None,
        "side is out of scope"
    );
}

#[test]
fn configured_branches_sync_both_directions_under_no_mirror() {
    configured_branch_syncs_both_directions_under(MirrorScope::None);
}

#[test]
fn configured_branches_sync_both_directions_under_an_unrelated_mirror() {
    configured_branch_syncs_both_directions_under(only(&["unrelated"]));
}

#[test]
fn mirror_naming_a_configured_or_nonexistent_branch_adds_no_mirror_only_work() {
    for name in ["main", "ghost"] {
        let fx = scoped_fixture();
        fx.branch_with_commit("side", fx.s0, "side.txt");
        add_commit(&fx.source_repo, "main", &[("m1.txt", "m1\n")]);

        fx.sync(only(&[name])).unwrap();

        assert!(
            has_file(
                &fx.dest_repo,
                dest_ref(&fx.dest_repo, "main").unwrap(),
                "m1.txt"
            ),
            "{name}: configured main still syncs"
        );
        assert_eq!(dest_ref(&fx.dest_repo, "side"), None, "{name}");
    }
}

#[test]
fn a_scoped_child_anchors_on_an_out_of_scope_parents_mapping() {
    let fx = scoped_fixture();
    let parent_tip = fx.branch_with_commit("parent", fx.s0, "parent.txt");
    fx.sync(MirrorScope::All).unwrap();
    let dest_parent = dest_ref(&fx.dest_repo, "parent").unwrap();
    fx.branch_with_commit("child", parent_tip, "child.txt");

    fx.sync(only(&["child"])).unwrap();

    let dest_child = fx
        .dest_repo
        .find_commit(dest_ref(&fx.dest_repo, "child").unwrap())
        .unwrap();
    assert_eq!(
        dest_child.parent_id(0).unwrap(),
        dest_parent,
        "the index includes out-of-scope parent's mapping"
    );
    assert_eq!(dest_ref(&fx.dest_repo, "parent"), Some(dest_parent));
}

#[test]
fn a_new_parent_run_after_its_scoped_child_reuses_the_childs_projection() {
    let fx = scoped_fixture();
    let parent_tip = fx.branch_with_commit("parent", fx.s0, "parent.txt");
    fx.branch_with_commit("child", parent_tip, "child.txt");

    fx.sync(only(&["child"])).unwrap();
    assert_eq!(dest_ref(&fx.dest_repo, "parent"), None);
    let dest_child = dest_ref(&fx.dest_repo, "child").unwrap();
    let shared = fx
        .dest_repo
        .find_commit(dest_child)
        .unwrap()
        .parent_id(0)
        .unwrap();
    assert_eq!(
        own_marker_counterpart(&fx.dest_repo, shared, "child"),
        Some(parent_tip),
        "the child replays the shared commit itself"
    );

    fx.sync(only(&["parent"])).unwrap();

    let dest_parent = fx
        .dest_repo
        .find_commit(dest_ref(&fx.dest_repo, "parent").unwrap())
        .unwrap();
    assert_eq!(dest_parent.parent_id(0).unwrap(), shared);
    assert_eq!(dest_parent.parent_count(), 1);
    assert_eq!(
        dest_parent.tree_id(),
        fx.dest_repo.find_commit(shared).unwrap().tree_id(),
        "the parent's tip is a 0044 marker on the child's projection"
    );
    assert_eq!(
        own_marker_counterpart(&fx.dest_repo, dest_parent.id(), "parent"),
        Some(parent_tip)
    );
    assert_eq!(dest_ref(&fx.dest_repo, "child"), Some(dest_child));
}

/// decisions/0052: the parent's dest tip `T` is its own content-changing
/// projection of `p1`, so its accounting set is `{T}`; the child's
/// projection `E2` of the pending `p2` sits directly on `T`, so `G == T`
/// and the lineage `(T, E2]` is one in-range mirror commit. Fast-forward:
/// the parent gets an alias on `E2` naming `p2`.
#[test]
fn an_existing_parent_run_after_its_scoped_child_fast_forwards_onto_the_childs_projection() {
    let fx = scoped_fixture();
    let p1 = fx.branch_with_commit("parent", fx.s0, "p1.txt");
    fx.sync(MirrorScope::All).unwrap();
    let dest_parent_before = dest_ref(&fx.dest_repo, "parent").unwrap();
    assert_eq!(
        own_marker_counterpart(&fx.dest_repo, dest_parent_before, "parent"),
        Some(p1)
    );
    let p2 = add_commit(&fx.source_repo, "parent", &[("p2.txt", "p2\n")]);
    fx.branch_with_commit("child", p2, "child.txt");

    fx.sync(only(&["child"])).unwrap();
    assert_eq!(dest_ref(&fx.dest_repo, "parent"), Some(dest_parent_before));
    let dest_child = dest_ref(&fx.dest_repo, "child").unwrap();
    let e2 = fx
        .dest_repo
        .find_commit(dest_child)
        .unwrap()
        .parent_id(0)
        .unwrap();
    assert_eq!(own_marker_counterpart(&fx.dest_repo, e2, "child"), Some(p2));
    assert_eq!(
        fx.dest_repo.find_commit(e2).unwrap().parent_id(0).unwrap(),
        dest_parent_before
    );

    fx.sync(only(&["parent"])).unwrap();

    let dest_parent = fx
        .dest_repo
        .find_commit(dest_ref(&fx.dest_repo, "parent").unwrap())
        .unwrap();
    assert_eq!(dest_parent.parent_count(), 1);
    assert_eq!(dest_parent.parent_id(0).unwrap(), e2);
    assert_eq!(
        dest_parent.tree_id(),
        fx.dest_repo.find_commit(e2).unwrap().tree_id()
    );
    assert_eq!(
        own_marker_counterpart(&fx.dest_repo, dest_parent.id(), "parent"),
        Some(p2)
    );
    assert_eq!(dest_ref(&fx.dest_repo, "child"), Some(dest_child));
}

#[test]
fn the_progress_total_excludes_out_of_scope_mirror_only_branches() {
    let branches = ["a", "b", "main"].map(String::from);
    let configured = ["main".to_owned()];
    let in_scope = source_to_dest_work(&branches, &configured, &only(&["a", "ghost"]));
    assert_eq!(in_scope, ["a", "main"]);
    assert_eq!(run_reporter(&configured, &in_scope, &[]).total(), 3);

    let none = source_to_dest_work(&branches, &configured, &MirrorScope::None);
    assert_eq!(none, ["main"]);
    assert_eq!(
        source_to_dest_work(&branches, &configured, &MirrorScope::All),
        branches
    );
}
