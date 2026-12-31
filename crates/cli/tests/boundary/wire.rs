//! Wire-level tests for `boundary` against a loopback stub.

use serde_json::Value;

use crate::common::stub::{
    exchange, exchange_sequence_with_remembered_workspace, exchange_with_remembered_workspace,
    request_body, request_line, workspace_found, workspace_not_found,
};
use crate::common::{assert_failure, assert_success};

const BOUNDARY: &str = r#"{"success":true,"data":{"id":"bnd-1","name":"scope","workspace_id":"ws-1","agent_id":"agent-1","assistant_actor_id":"actor-9"}}"#;
const EMPTY_PAGE: &str = r#"{"success":true,"data":{"items":[]}}"#;

fn body_json(request: &str) -> Value {
    serde_json::from_str(request_body(request)).expect("request body is JSON")
}

#[test]
fn list_uses_the_remembered_workspace_as_a_query_parameter() {
    let args = ["boundary", "list", "--page-size", "5", "--name", "scope"];
    let (requests, output, _) = exchange_sequence_with_remembered_workspace(
        &[EMPTY_PAGE, &workspace_found("ws-1")],
        "ws-1",
        &args,
    );
    assert_success(&output, &args);
    assert_eq!(
        request_line(&requests[0]),
        "GET /api/v3/boundaries?workspace_id=ws-1&page_size=5&name_fuzzy=scope HTTP/1.1"
    );
    // An empty page is checked against the workspace itself.
    assert_eq!(
        request_line(&requests[1]),
        "GET /api/v3/workspaces/ws-1 HTTP/1.1"
    );
}

#[test]
fn list_of_a_missing_workspace_fails_with_workspace_not_found() {
    let args = ["boundary", "list", "--workspace", "ws-gone"];
    let (_, output, _) = exchange_sequence_with_remembered_workspace(
        &[EMPTY_PAGE, &workspace_not_found("ws-gone")],
        "ws-1",
        &args,
    );
    let printed = assert_failure(&output, &args);
    assert!(printed.contains("[WORKSPACE_NOT_FOUND]"), "{printed}");
}

#[test]
fn create_sends_the_workspace_and_every_scope() {
    let args = [
        "boundary",
        "create",
        "--name",
        "scope",
        "--custom-id",
        "c-1",
        "--projects",
        "proj-1, proj-2",
        "--human-actor",
        "actor-1",
        "--agent",
        "agent-1",
    ];
    let (request, output) = exchange_with_remembered_workspace(BOUNDARY, "ws-1", &args);
    let stdout = assert_success(&output, &args);
    assert_eq!(request_line(&request), "POST /api/v3/boundaries HTTP/1.1");
    assert_eq!(
        body_json(&request),
        serde_json::json!({
            "name": "scope",
            "workspace_id": "ws-1",
            "custom_id": "c-1",
            "project_ids": ["proj-1", "proj-2"],
            "human_actor_id": "actor-1",
            "agent_id": "agent-1"
        })
    );
    let printed: Value = serde_json::from_str(&stdout).expect("stdout JSON");
    assert_eq!(
        printed["assistant_actor_id"], "actor-9",
        "undocumented fields survive"
    );
}

#[test]
fn create_with_an_explicit_workspace_sends_only_the_name() {
    let args = [
        "boundary",
        "create",
        "--workspace",
        "ws-2",
        "--name",
        "scope",
    ];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        body_json(&request),
        serde_json::json!({"name": "scope", "workspace_id": "ws-2"})
    );
}

#[test]
fn get_by_custom_id_sets_the_query_flag() {
    let args = ["boundary", "get", "c-1", "--by-custom-id"];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "GET /api/v3/boundaries/c-1?by_custom_id=true HTTP/1.1"
    );

    let args = ["boundary", "get", "bnd-1"];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "GET /api/v3/boundaries/bnd-1 HTTP/1.1"
    );
}

#[test]
fn update_sends_values_and_spells_clears_the_way_the_api_does() {
    let args = [
        "boundary",
        "update",
        "bnd-1",
        "--name",
        "renamed",
        "--clear-projects",
        "--clear-human-actor",
        "--agent",
        "agent-2",
    ];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "PATCH /api/v3/boundaries/bnd-1 HTTP/1.1"
    );
    assert_eq!(
        body_json(&request),
        serde_json::json!({
            "name": "renamed",
            "project_ids": [],
            "human_actor_id": "",
            "agent_id": "agent-2"
        })
    );

    let args = ["boundary", "update", "bnd-1", "--clear-agent"];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(body_json(&request), serde_json::json!({"agent_id": ""}));
}

#[test]
fn search_posts_the_query_and_options_to_the_boundary() {
    let results = r#"{"success":true,"data":{"documents":[],"facts":[{"id":"fact-1","fact":"likes tea","rank":1}],"databases":[]}}"#;
    let args = [
        "boundary",
        "search",
        "bnd-1",
        " tea ",
        "--types",
        "fact,document",
        "--top-k",
        "3",
        "--effort",
        "high",
    ];
    let (request, output) = exchange(results, &args);
    let stdout = assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "POST /api/v3/boundaries/bnd-1/memories/search HTTP/1.1"
    );
    assert_eq!(
        body_json(&request),
        serde_json::json!({
            "query": "tea",
            "memory_types": ["fact", "document"],
            "top_k": 3,
            "search_effort": "high"
        }),
        "no project or actor filter: the boundary is always searched whole"
    );
    let printed: Value = serde_json::from_str(&stdout).expect("stdout JSON");
    assert_eq!(printed["facts"][0]["id"], "fact-1");

    let args = ["boundary", "search", "bnd-1", "tea", "--compact"];
    let (request, output) = exchange(results, &args);
    let stdout = assert_success(&output, &args);
    assert_eq!(body_json(&request), serde_json::json!({"query": "tea"}));
    let printed: Value = serde_json::from_str(&stdout).expect("stdout JSON");
    assert_eq!(printed["facts"][0]["fact"], "likes tea");
}

#[test]
fn delete_prints_a_confirmation() {
    let args = ["boundary", "delete", "bnd-1"];
    let (request, output) = exchange(r#"{"success":true}"#, &args);
    let stdout = assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "DELETE /api/v3/boundaries/bnd-1 HTTP/1.1"
    );
    assert!(stdout.contains("Deleted boundary `bnd-1`"), "{stdout}");
}

#[test]
fn read_only_projects_are_sent_apart_from_the_read_write_ones() {
    let args = [
        "boundary",
        "create",
        "--workspace",
        "ws-2",
        "--name",
        "scope",
        "--projects",
        "proj-1",
        "--read-only-projects",
        "proj-2, proj-3",
    ];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        body_json(&request),
        serde_json::json!({
            "name": "scope",
            "workspace_id": "ws-2",
            "project_ids": ["proj-1"],
            "read_only_project_ids": ["proj-2", "proj-3"]
        })
    );

    let args = [
        "boundary",
        "update",
        "bnd-1",
        "--read-only-projects",
        "proj-4",
    ];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        body_json(&request),
        serde_json::json!({"read_only_project_ids": ["proj-4"]})
    );

    let args = ["boundary", "update", "bnd-1", "--clear-read-only-projects"];
    let (request, output) = exchange(BOUNDARY, &args);
    assert_success(&output, &args);
    assert_eq!(
        body_json(&request),
        serde_json::json!({"read_only_project_ids": []})
    );
}
