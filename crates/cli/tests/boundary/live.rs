//! Live `boundary` tests (require `MEMORYLAKE_API_KEY`).
//!
//! Boundaries are created in the account's default workspace rather than a
//! fresh one. The boundary itself is deleted again, including when an
//! intermediate assertion fails.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::common::{
    assert_failure, assert_success, live_base_url, login_args, require_api_key, run,
    scratch_workspace, temp_home, unique_name,
};

fn login_default(home: &Path, api_key: &str) {
    let base_url = live_base_url();
    let args = login_args(api_key, "default", base_url.as_deref());
    assert_success(&run(home, &args), &args);
}

fn parse_json(stdout: &str, what: &str) -> Value {
    serde_json::from_str(stdout).unwrap_or_else(|err| panic!("parse {what} JSON: {err}\n{stdout}"))
}

/// The account's default workspace, which may sit several pages in.
fn default_workspace(home: &Path) -> String {
    let mut token: Option<String> = None;
    loop {
        let mut args = vec!["ws", "list", "--page-size", "100"];
        if let Some(token) = &token {
            args.extend(["--continuation-token", token.as_str()]);
        }
        let page = parse_json(&assert_success(&run(home, &args), &args), "ws list");
        if let Some(found) = page["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|ws| ws["custom_id"] == "_sys_default_workspace")
        {
            return found["id"].as_str().expect("workspace id").to_string();
        }
        match page["continuation_token"].as_str() {
            Some(next) if !next.is_empty() => token = Some(next.to_string()),
            _ => panic!("account has no `_sys_default_workspace` on any page"),
        }
    }
}

/// Deletes the boundary when the test ends, including on an assertion panic.
struct BoundaryCleanup {
    home: PathBuf,
    id: String,
}

impl Drop for BoundaryCleanup {
    fn drop(&mut self) {
        // Deleting an absent boundary succeeds, so this is safe to run even
        // after the test deleted it itself.
        let _ = run(&self.home, &["boundary", "delete", self.id.as_str()]);
    }
}

#[test]
fn boundary_lifecycle_create_list_get_update_delete() {
    let api_key = require_api_key();
    let home = temp_home();
    login_default(&home, &api_key);
    let workspace = default_workspace(&home);

    let name = unique_name("bnd");
    let custom_id = unique_name("bnd-cid");
    let args = [
        "boundary",
        "create",
        "--workspace",
        workspace.as_str(),
        "--name",
        name.as_str(),
        "--custom-id",
        custom_id.as_str(),
    ];
    let created = parse_json(&assert_success(&run(&home, &args), &args), "create");
    let id = created["id"]
        .as_str()
        .expect("create returns an id")
        .to_string();
    let _cleanup = BoundaryCleanup {
        home: home.clone(),
        id: id.clone(),
    };
    assert_eq!(created["workspace_id"], workspace.as_str());
    assert!(created.get("project_ids").is_none(), "{created}");

    let args = [
        "boundary",
        "list",
        "--workspace",
        workspace.as_str(),
        "--name",
        name.as_str(),
    ];
    let listed = parse_json(&assert_success(&run(&home, &args), &args), "list");
    assert!(
        listed["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["id"] == id.as_str()),
        "created boundary missing from list: {listed}"
    );

    let args = ["boundary", "get", custom_id.as_str(), "--by-custom-id"];
    let fetched = parse_json(&assert_success(&run(&home, &args), &args), "get");
    assert_eq!(fetched["id"], id.as_str());

    let renamed = format!("{name}-renamed");
    let args = [
        "boundary",
        "update",
        id.as_str(),
        "--name",
        renamed.as_str(),
        "--clear-agent",
    ];
    let updated = parse_json(&assert_success(&run(&home, &args), &args), "update");
    assert_eq!(updated["name"], renamed.as_str());
    assert!(updated.get("agent_id").is_none(), "{updated}");

    let args = ["boundary", "delete", id.as_str()];
    assert_success(&run(&home, &args), &args);

    let args = ["boundary", "get", id.as_str()];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(err.contains("NOT_FOUND"), "{err}");

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_project_outside_the_workspace_is_refused() {
    let api_key = require_api_key();
    let home = temp_home();
    login_default(&home, &api_key);
    let workspace = default_workspace(&home);

    let name = unique_name("bnd-bad");
    let args = [
        "boundary",
        "create",
        "--workspace",
        workspace.as_str(),
        "--name",
        name.as_str(),
        "--projects",
        "proj-does-not-exist",
    ];
    let output = run(&home, &args);
    if output.status.success() {
        // Refusal was expected; don't leave the boundary behind before failing.
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(id) = serde_json::from_str::<Value>(&stdout)
            .ok()
            .and_then(|created| created["id"].as_str().map(str::to_string))
        {
            let _ = run(&home, &["boundary", "delete", id.as_str()]);
        }
        panic!("boundary create with an unknown project succeeded (removed again):\n{stdout}");
    }
    let err = assert_failure(&output, &args);
    assert!(err.contains("INVALID_ARGUMENT"), "{err}");

    let _ = fs::remove_dir_all(&home);
}

/// Deletes the project when the test ends, including on an assertion panic.
struct ProjectCleanup<'a> {
    home: &'a Path,
    workspace: &'a str,
    id: String,
}

impl<'a> ProjectCleanup<'a> {
    fn create(home: &'a Path, workspace: &'a str) -> Self {
        let name = unique_name("bnd-proj");
        let args = [
            "project",
            "create",
            "--workspace",
            workspace,
            "--name",
            name.as_str(),
            "--custom-id",
            name.as_str(),
        ];
        let created = parse_json(&assert_success(&run(home, &args), &args), "project create");
        Self {
            home,
            workspace,
            id: created["id"].as_str().expect("project id").to_string(),
        }
    }
}

impl Drop for ProjectCleanup<'_> {
    fn drop(&mut self) {
        let args = [
            "project",
            "delete",
            "--workspace",
            self.workspace,
            self.id.as_str(),
        ];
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

#[test]
fn read_only_projects_are_stored_replaced_and_cleared() {
    let api_key = require_api_key();
    let home = temp_home();
    login_default(&home, &api_key);
    let workspace = scratch_workspace(&home);
    let first = ProjectCleanup::create(&home, &workspace);
    let second = ProjectCleanup::create(&home, &workspace);

    let name = unique_name("bnd-ro");
    let args = [
        "boundary",
        "create",
        "--workspace",
        workspace.as_str(),
        "--name",
        name.as_str(),
        "--projects",
        first.id.as_str(),
        "--read-only-projects",
        second.id.as_str(),
    ];
    let created = parse_json(&assert_success(&run(&home, &args), &args), "create");
    let id = created["id"]
        .as_str()
        .expect("create returns an id")
        .to_string();
    // Declared after the projects, so it is deleted before them.
    let boundary = BoundaryCleanup {
        home: home.clone(),
        id: id.clone(),
    };

    // Read back rather than trusting the write's own response: a server that
    // does not know the field accepts the request and drops the list.
    let stored = || {
        let args = ["boundary", "get", id.as_str()];
        let boundary = parse_json(&assert_success(&run(&home, &args), &args), "get");
        (
            boundary["project_ids"].clone(),
            boundary["read_only_project_ids"].clone(),
        )
    };
    assert_eq!(stored(), (json!([first.id]), json!([second.id])));

    // A project cannot be in both lists, and a refused update changes nothing.
    let args = [
        "boundary",
        "update",
        id.as_str(),
        "--read-only-projects",
        first.id.as_str(),
    ];
    let err = assert_failure(&run(&home, &args), &args);
    assert!(err.contains("INVALID_ARGUMENT"), "{err}");
    assert_eq!(stored(), (json!([first.id]), json!([second.id])));

    // Both lists are replaced together, so the projects can trade places.
    let args = [
        "boundary",
        "update",
        id.as_str(),
        "--projects",
        second.id.as_str(),
        "--read-only-projects",
        first.id.as_str(),
    ];
    assert_success(&run(&home, &args), &args);
    assert_eq!(stored(), (json!([second.id]), json!([first.id])));

    // Clearing one list leaves the other; an empty list is absent.
    let args = [
        "boundary",
        "update",
        id.as_str(),
        "--clear-read-only-projects",
    ];
    assert_success(&run(&home, &args), &args);
    assert_eq!(stored(), (json!([second.id]), Value::Null));

    drop(boundary);
    drop(second);
    drop(first);
    let _ = fs::remove_dir_all(&home);
}
