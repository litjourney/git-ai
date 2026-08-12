//! Tests for the `git_ai_hooks.post_notes_updated` payload.
//!
//! TDD: `post_notes_updated_payload_includes_work_dir` defines the expected
//! behavior BEFORE implementation -- it fails until `work_dir` is added to the
//! payload built in `src/authorship/git_ai_hooks.rs`.

use crate::repos::test_file::ExpectedLineExt;
use crate::repos::test_repo::TestRepo;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// Shell command that copies the hook's stdin payload verbatim into `dump_path`.
///
/// Hook commands are handed to `sh -c` (or `cmd /C` on Windows) by
/// `spawn_shell_command`, so a plain redirect is enough -- no script file needed.
fn stdin_capture_command(dump_path: &Path) -> String {
    let dump = dump_path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        format!("more > \"{}\"", dump)
    } else {
        format!("cat > \"{}\"", dump)
    }
}

/// The hook is spawned asynchronously, so poll until it has written its payload.
fn wait_for_hook_payload(dump_path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(contents) = fs::read_to_string(dump_path) {
            let trimmed = contents.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "post_notes_updated hook never wrote a payload to {}",
            dump_path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn canonical(path: &Path) -> std::path::PathBuf {
    fs::canonicalize(path).unwrap_or_else(|e| panic!("failed to canonicalize {:?}: {}", path, e))
}

#[test]
fn post_notes_updated_payload_includes_work_dir() {
    let dump_dir = tempfile::tempdir().expect("failed to create hook dump dir");
    let dump_path = dump_dir.path().join("payload.json");

    // The hook fires inside the daemon (src/daemon.rs calls post_commit in-process),
    // and the daemon resolves `Config` once at startup. Handing the hook config to the
    // daemon as GIT_AI_TEST_CONFIG_PATCH is therefore the only way to have it in place
    // before the daemon reads it -- `patch_git_ai_config` lands too late.
    let hook_patch = serde_json::json!({
        "git_ai_hooks": {
            "post_notes_updated": [stdin_capture_command(&dump_path)],
        }
    })
    .to_string();
    let repo = TestRepo::new_with_daemon_env(&[("GIT_AI_TEST_CONFIG_PATCH", hook_patch.as_str())]);

    let file_path = repo.path().join("example.txt");
    fs::write(&file_path, "AI line\n").expect("failed to write example.txt");
    repo.git_ai(&["checkpoint", "mock_ai", "example.txt"])
        .expect("mock_ai checkpoint should succeed");
    repo.stage_all_and_commit("Initial commit")
        .expect("commit should succeed");

    let mut file = repo.filename("example.txt");
    file.assert_committed_lines(crate::lines!["AI line".ai()]);

    repo.sync_daemon();

    let payload = wait_for_hook_payload(&dump_path);
    let entries: Vec<serde_json::Value> = serde_json::from_str(&payload)
        .unwrap_or_else(|e| panic!("hook payload is not a JSON array: {} -- {}", e, payload));
    let entry = entries
        .first()
        .unwrap_or_else(|| panic!("hook payload had no entries: {}", payload));

    let work_dir = entry
        .get("work_dir")
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("payload entry is missing work_dir: {}", entry));
    assert_eq!(
        canonical(Path::new(work_dir)),
        canonical(repo.path()),
        "work_dir should point at the repository working directory"
    );

    // The pre-existing fields must keep working.
    assert!(
        entry
            .get("commit_sha")
            .and_then(|value| value.as_str())
            .is_some_and(|sha| !sha.is_empty()),
        "payload entry is missing commit_sha: {}",
        entry
    );
    assert!(
        entry.get("note_content").is_some(),
        "payload entry is missing note_content: {}",
        entry
    );
    assert!(
        entry.get("branch").is_some(),
        "payload entry is missing branch: {}",
        entry
    );
}
