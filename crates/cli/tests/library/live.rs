//! Live `library` / `lib` tests (require `MEMORYLAKE_API_KEY`).
//!
//! Each test creates its own scratch folder under the workspace root and
//! deletes it at the end. Cleanup runs on the normal path only; a failing test
//! deliberately leaves its folder behind for inspection. Deletion never targets
//! anything the test did not create.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::{
    assert_failure, assert_success, live_base_url, login_args, require_api_key, run,
    run_with_input, scratch_file, temp_home, unique_name,
};

/// Large enough to span more than one upload part (parts were 5 MiB at this
/// size when the binding was written; the assertion checks the real outcome).
const MULTIPART_BYTES: u64 = 6 * 1024 * 1024;

fn login(home: &Path, api_key: &str) {
    // `run` strips MEMORYLAKE_BASE_URL from the child environment, so a
    // non-default endpoint has to be pinned onto the temp-`$HOME` profile here
    // or every later command in the test would silently target the default.
    let base_url = live_base_url();
    let args = login_args(api_key, "default", base_url.as_deref());
    assert_success(&run(home, &args), &args);
}

fn json(stdout: &str) -> Value {
    serde_json::from_str(stdout).unwrap_or_else(|err| panic!("parse JSON output: {err}\n{stdout}"))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a string `{key}` in {value}"))
}

/// Create a scratch folder under the workspace root and return its item id.
fn make_scratch_folder(home: &Path, tag: &str) -> String {
    let name = unique_name(tag);
    let args = ["library", "mkdir", name.as_str(), "--on-conflict", "deny"];
    let created = json(&assert_success(&run(home, &args), &args));
    assert_eq!(field(&created, "name"), name, "deny must not rename");
    field(&created, "item_id").to_string()
}

fn delete_scratch_folder(home: &Path, item_id: &str) {
    let args = ["library", "delete", item_id];
    let stdout = assert_success(&run(home, &args), &args);
    assert!(stdout.contains("Deleted item"));
}

#[test]
fn multipart_upload_get_and_cascading_delete() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);
    let folder = make_scratch_folder(&home, "cli-multipart");

    let (dir, path) = scratch_file("cli-multipart", MULTIPART_BYTES);
    let source = path.to_str().expect("utf-8 scratch path");
    let args = ["lib", "upload", source, "--parent", folder.as_str()];
    // The debug log is the only place the CLI says how the server split the
    // file, so it is turned on for this one command and read below.
    let output = run_with_input(&home, &args, "", &[("RUST_LOG", "debug")]);
    let uploaded = json(&assert_success(&output, &args));
    let file_id = field(&uploaded, "item_id").to_string();
    assert_eq!(field(&uploaded, "name"), "payload.bin");
    let _ = fs::remove_dir_all(&dir);

    // One part would mean the multi-part assembly path was never exercised.
    // Counted from what the CLI did rather than read off the stored ETag: the
    // server used to return the storage layer's composite `<hash>-<parts>`
    // there and now returns a hash of the whole file, which says nothing
    // about parts.
    let parts = String::from_utf8_lossy(&output.stderr)
        .matches("uploading part")
        .count();
    assert!(
        parts > 1,
        "expected the file to go up in several parts, the log shows {parts}"
    );

    let args = ["library", "get", file_id.as_str()];
    let fetched = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(
        fetched.get("size").and_then(Value::as_u64),
        Some(MULTIPART_BYTES),
        "uploaded size must match the local file exactly"
    );
    assert_eq!(fetched.get("type").and_then(Value::as_str), Some("file"));

    // The file must be visible in its parent listing.
    let args = ["lib", "list", folder.as_str()];
    let listing = json(&assert_success(&run(&home, &args), &args));
    let items = listing["items"].as_array().expect("items array");
    assert_eq!(items.len(), 1);
    assert_eq!(field(&items[0], "item_id"), file_id);

    delete_scratch_folder(&home, &folder);

    // Deleting the folder must take the file with it.
    let args = ["library", "get", file_id.as_str()];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(
        err.contains("NOT_FOUND") || err.contains("not found"),
        "nested file should be gone after the folder delete: {err}"
    );

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn single_part_upload_with_explicit_name() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);
    let folder = make_scratch_folder(&home, "cli-single");

    let (dir, path) = scratch_file("cli-single", 2_048);
    let source = path.to_str().expect("utf-8 scratch path");
    let args = [
        "lib",
        "upload",
        source,
        "--parent",
        folder.as_str(),
        "--name",
        "renamed.bin",
    ];
    let uploaded = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(field(&uploaded, "name"), "renamed.bin");
    let _ = fs::remove_dir_all(&dir);

    let args = ["library", "get", field(&uploaded, "item_id")];
    let fetched = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(fetched.get("size").and_then(Value::as_u64), Some(2_048));

    delete_scratch_folder(&home, &folder);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn list_defaults_to_the_workspace_root() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);

    let args = ["lib", "list", "--page-size", "1"];
    let listing = json(&assert_success(&run(&home, &args), &args));
    assert!(listing.get("items").is_some_and(Value::is_array));

    // Explicit MY_SPACE must behave identically to the default.
    let args = ["lib", "list", "MY_SPACE", "--page-size", "1"];
    let explicit = json(&assert_success(&run(&home, &args), &args));
    assert!(explicit.get("items").is_some_and(Value::is_array));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn get_accepts_the_root_alias() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);

    let args = ["library", "get", "MY_SPACE"];
    let root = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(root.get("type").and_then(Value::as_str), Some("directory"));
    assert!(!field(&root, "item_id").is_empty());

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn on_conflict_deny_surfaces_the_conflict() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);
    let folder = make_scratch_folder(&home, "cli-conflict");

    // Same name again under `deny`. If the strategy were sent as a query
    // parameter the server would ignore it and rename instead of failing.
    let name = {
        let args = ["library", "get", folder.as_str()];
        let item = json(&assert_success(&run(&home, &args), &args));
        field(&item, "name").to_string()
    };
    let args = ["library", "mkdir", name.as_str(), "--on-conflict", "deny"];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(
        err.contains("DRIVE_ITEM_CONFLICT"),
        "expected a conflict error: {err}"
    );

    delete_scratch_folder(&home, &folder);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn upload_rejects_an_empty_file_locally() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);

    let (dir, path) = scratch_file("cli-empty", 0);
    let source = path.to_str().expect("utf-8 scratch path");
    let args = ["lib", "upload", source];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(
        err.contains("empty file") && err.contains("at least 1 byte"),
        "unexpected error output: {err}"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn deleting_the_workspace_root_is_refused() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);

    let args = ["library", "delete", "MY_SPACE"];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(
        err.contains("DRIVE_SYSTEM_FOLDER_PROTECTED"),
        "the workspace root must be protected: {err}"
    );

    let _ = fs::remove_dir_all(&home);
}

/// Deletes a scratch folder when the test ends, including on a panic.
struct FolderCleanup<'a> {
    home: &'a Path,
    item_id: String,
}

impl Drop for FolderCleanup<'_> {
    fn drop(&mut self) {
        let args = ["library", "delete", self.item_id.as_str()];
        let output = run(self.home, &args);
        if !output.status.success() {
            eprintln!(
                "cleanup: `memorylake {}` failed:\n{}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

/// The `x_attrs` of `name` in a listing of `parent` restricted to `keys`.
fn listed_xattrs(home: &Path, parent: &str, name: &str, keys: &str) -> Value {
    let args = ["library", "list", parent, "--xattr-keys", keys];
    let listing = json(&assert_success(&run(home, &args), &args));
    listing["items"]
        .as_array()
        .unwrap_or_else(|| panic!("listing has items: {listing}"))
        .iter()
        .find(|item| item["name"] == name)
        .unwrap_or_else(|| panic!("`{name}` is listed: {listing}"))["x_attrs"]
        .clone()
}

#[test]
fn xattrs_are_created_merged_listed_and_deleted() {
    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);
    let folder = FolderCleanup {
        home: &home,
        item_id: make_scratch_folder(&home, "cli-lib-xattrs"),
    };
    let parent = folder.item_id.as_str();

    let args = [
        "library",
        "mkdir",
        "tagged",
        "--parent",
        parent,
        "--xattrs",
        r#"{"team":"core","stage":"draft"}"#,
    ];
    let tagged = field(&json(&assert_success(&run(&home, &args), &args)), "item_id").to_string();
    assert_eq!(
        listed_xattrs(&home, parent, "tagged", "team,stage"),
        serde_json::json!({"team": "core", "stage": "draft"})
    );

    // `set` merges: `team` survives, `stage` is overwritten, `owner` is new.
    let args = [
        "library",
        "xattr",
        "set",
        tagged.as_str(),
        "--attrs",
        r#"{"stage":"final","owner":"cli"}"#,
    ];
    assert_success(&run(&home, &args), &args);
    assert_eq!(
        listed_xattrs(&home, parent, "tagged", "team,stage,owner"),
        serde_json::json!({"team": "core", "stage": "final", "owner": "cli"})
    );
    // `--xattr-keys` limits the listing to the keys asked for.
    assert_eq!(
        listed_xattrs(&home, parent, "tagged", "owner"),
        serde_json::json!({"owner": "cli"})
    );

    let args = [
        "library",
        "xattr",
        "delete",
        tagged.as_str(),
        "--keys",
        "team,owner",
    ];
    assert_success(&run(&home, &args), &args);
    assert_eq!(
        listed_xattrs(&home, parent, "tagged", "team,stage,owner"),
        serde_json::json!({"stage": "final"})
    );

    drop(folder);
    let _ = fs::remove_dir_all(&home);
}

/// Write `content` to `name` in a scratch directory; the caller removes the
/// directory.
fn scratch_content(tag: &str, name: &str, content: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(unique_name(tag));
    fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join(name);
    fs::write(&path, content).expect("write scratch content");
    (dir, path)
}

/// `library versions` of `item_id` as (version, size, name), newest first.
fn versions_of(home: &Path, item_id: &str) -> Vec<(String, Option<u64>, Option<String>)> {
    let args = ["library", "versions", item_id];
    let listing = json(&assert_success(&run(home, &args), &args));
    listing["items"]
        .as_array()
        .unwrap_or_else(|| panic!("versions has items: {listing}"))
        .iter()
        .map(|item| {
            (
                field(item, "version").to_string(),
                item["size"].as_u64(),
                item["name"].as_str().map(str::to_string),
            )
        })
        .collect()
}

#[test]
fn overwrite_adds_a_version_only_when_the_content_changes() {
    const FIRST: &str = "first content\n";
    const SECOND: &str = "second content, which is longer\n";

    let api_key = require_api_key();
    let home = temp_home();
    login(&home, &api_key);
    let folder = FolderCleanup {
        home: &home,
        item_id: make_scratch_folder(&home, "cli-lib-versions"),
    };

    let (first_dir, first) = scratch_content("cli-lib-versions", "notes.txt", FIRST);
    let (second_dir, second) = scratch_content("cli-lib-versions", "local.txt", SECOND);
    let args = [
        "library",
        "upload",
        first.to_str().expect("utf-8 scratch path"),
        "--parent",
        folder.item_id.as_str(),
    ];
    let file = field(&json(&assert_success(&run(&home, &args), &args)), "item_id").to_string();

    let original = versions_of(&home, &file);
    assert_eq!(
        original.len(),
        1,
        "a new file has one version: {original:?}"
    );
    let old_version = original[0].0.clone();
    assert_eq!(original[0].1, Some(FIRST.len() as u64));

    // New bytes and a new name in one step: same file, a new version.
    let args = [
        "library",
        "overwrite",
        file.as_str(),
        second.to_str().expect("utf-8 scratch path"),
        "--name",
        "renamed.txt",
    ];
    let overwritten = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(field(&overwritten, "item_id"), file);
    assert_eq!(field(&overwritten, "name"), "renamed.txt");
    let new_version = field(&overwritten, "version").to_string();
    assert_ne!(new_version, old_version);

    // Newest first, each with the size and the name it was written with.
    let both = vec![
        (
            new_version.clone(),
            Some(SECOND.len() as u64),
            Some("renamed.txt".to_string()),
        ),
        (
            old_version.clone(),
            Some(FIRST.len() as u64),
            Some("notes.txt".to_string()),
        ),
    ];
    assert_eq!(versions_of(&home, &file), both);

    let args = ["library", "get", file.as_str()];
    let item = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(field(&item, "name"), "renamed.txt");
    assert_eq!(item["size"].as_u64(), Some(SECOND.len() as u64));

    // The same bytes again add nothing. Without `--name` the file keeps its
    // own name rather than taking the local file's.
    let args = [
        "library",
        "overwrite",
        file.as_str(),
        second.to_str().expect("utf-8 scratch path"),
    ];
    let repeated = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(field(&repeated, "version"), new_version);
    assert_eq!(field(&repeated, "name"), "renamed.txt");
    assert_eq!(versions_of(&home, &file), both);

    // One version per page: the token leads to the older one.
    let args = ["library", "versions", file.as_str(), "--page-size", "1"];
    let page = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(page["items"].as_array().map(Vec::len), Some(1), "{page}");
    assert_eq!(field(&page["items"][0], "version"), new_version);
    let args = [
        "library",
        "versions",
        file.as_str(),
        "--page-size",
        "1",
        "--continuation-token",
        field(&page, "continuation_token"),
    ];
    let page = json(&assert_success(&run(&home, &args), &args));
    assert_eq!(field(&page["items"][0], "version"), old_version);

    let args = ["library", "versions", folder.item_id.as_str()];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(
        err.contains("INVALID_ARGUMENT"),
        "a folder has no versions: {err}"
    );

    drop(folder);
    let _ = fs::remove_dir_all(&first_dir);
    let _ = fs::remove_dir_all(&second_dir);
    let _ = fs::remove_dir_all(&home);
}
