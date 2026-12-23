//! Wire-level `library` tests against a loopback stub of the API.
//!
//! Library item ids embed a `:` that must reach the wire unencoded, and the
//! extended-attribute endpoints carry their payload in two different places:
//! a JSON body for `set`, a comma-separated `key` query for `delete`.

use serde_json::{Value, json};

use crate::common::assert_success;
use crate::common::stub::{exchange, request_body, request_line};

const ITEM: &str = "sc-a:inode-b";
const VOID: &str = r#"{"success":true,"message":"Xattrs set successfully"}"#;
const CREATED: &str = r#"{"success":true,"data":{"uri":"drive://d/sc-a:inode-c","item_id":"sc-a:inode-c","name":"docs"}}"#;

fn body_of(request: &str) -> Value {
    serde_json::from_str(request_body(request)).expect("request body is JSON")
}

#[test]
fn xattr_set_puts_the_map_and_confirms_the_keys() {
    let args = [
        "library",
        "xattr",
        "set",
        ITEM,
        "--attrs",
        r#"{"team":"core","owner":"me"}"#,
    ];
    let (request, output) = exchange(VOID, &args);
    let stdout = assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "PUT /api/v1/drives/items/sc-a:inode-b/xattrs HTTP/1.1"
    );
    assert_eq!(
        body_of(&request),
        json!({"x_attrs": {"team": "core", "owner": "me"}})
    );
    assert!(
        stdout.contains("owner, team") && stdout.contains(ITEM),
        "{stdout}"
    );
}

#[test]
fn xattr_delete_sends_the_keys_comma_separated() {
    let args = ["lib", "xattr", "delete", ITEM, "--keys", "team, owner"];
    let (request, output) = exchange(VOID, &args);
    let stdout = assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "DELETE /api/v1/drives/items/sc-a:inode-b/xattrs?key=team%2Cowner HTTP/1.1"
    );
    assert!(stdout.contains("team, owner"), "{stdout}");
}

#[test]
fn mkdir_sends_xattrs_only_when_given() {
    let args = ["library", "mkdir", "docs"];
    let (request, output) = exchange(CREATED, &args);
    assert_success(&output, &args);
    assert_eq!(
        body_of(&request),
        json!({"item_type": "folder", "parent_item_id": "MY_SPACE", "name": "docs"})
    );

    let args = ["library", "mkdir", "docs", "--xattrs", r#"{"team":"core"}"#];
    let (request, output) = exchange(CREATED, &args);
    assert_success(&output, &args);
    assert_eq!(request_line(&request), "POST /api/v1/drives/items HTTP/1.1");
    assert_eq!(
        body_of(&request),
        json!({
            "item_type": "folder",
            "parent_item_id": "MY_SPACE",
            "name": "docs",
            "x_attrs": {"team": "core"}
        })
    );
}

#[test]
fn list_asks_for_the_named_xattr_keys() {
    let args = ["library", "list", ITEM, "--xattr-keys", "team,owner"];
    let (request, output) = exchange(r#"{"success":true,"data":{"items":[]}}"#, &args);
    assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "GET /api/v1/drives/items/sc-a:inode-b/children?with_xattr_keys=team%2Cowner HTTP/1.1"
    );
}

#[test]
fn delete_with_one_id_uses_the_single_item_endpoint() {
    let args = ["library", "delete", ITEM];
    let (request, output) = exchange(VOID, &args);
    assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "DELETE /api/v1/drives/items/sc-a:inode-b HTTP/1.1"
    );
}

#[test]
fn delete_with_several_ids_posts_one_batch() {
    let args = ["library", "delete", ITEM, "sc-a:inode-c"];
    let (request, output) = exchange(VOID, &args);
    let stdout = assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "POST /api/v1/drives/items/delete HTTP/1.1"
    );
    assert_eq!(
        body_of(&request),
        json!({"item_ids": [ITEM, "sc-a:inode-c"]})
    );
    assert!(stdout.contains("Deleted 2 items"), "{stdout}");
}

const ACCESS: &str = r#"{"success":true,"data":{"item_id":"sc-a:inode-b","entries":[],"capabilities":{"can_grant":true},"no_inherit":false}}"#;

#[test]
fn access_get_reads_the_access_list() {
    let args = ["library", "access", "get", ITEM];
    let (request, output) = exchange(ACCESS, &args);
    let stdout = assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "GET /api/v1/drives/items/sc-a:inode-b/access HTTP/1.1"
    );
    assert!(stdout.contains("can_grant"), "{stdout}");
}

#[test]
fn access_grant_puts_subject_and_permissions() {
    let args = [
        "library",
        "access",
        "grant",
        ITEM,
        "--subject-type",
        "role",
        "--subject-id",
        "tenant_member",
        "--granted",
        "pkg:memorylake:drive_item_read, memorylake:drive_item:add",
    ];
    let (request, output) = exchange(ACCESS, &args);
    assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "PUT /api/v1/drives/items/sc-a:inode-b/access HTTP/1.1"
    );
    assert_eq!(
        body_of(&request),
        json!({"subject": {"type": "role", "id": "tenant_member"},
               "granted": ["pkg:memorylake:drive_item_read", "memorylake:drive_item:add"]})
    );
}

#[test]
fn access_revoke_sends_the_subject_in_the_query() {
    let args = ["library", "access", "revoke", ITEM, "--subject-type", "all"];
    let (request, output) = exchange(ACCESS, &args);
    assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "DELETE /api/v1/drives/items/sc-a:inode-b/access?subject_type=all HTTP/1.1"
    );
}

#[test]
fn access_inherit_puts_the_flag() {
    let args = ["library", "access", "inherit", ITEM, "--inherit", "false"];
    let (request, output) = exchange(ACCESS, &args);
    assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "PUT /api/v1/drives/items/sc-a:inode-b/inherit HTTP/1.1"
    );
    assert_eq!(body_of(&request), json!({"inherit": false}));
}

#[test]
fn delete_allow_missing_goes_in_the_query() {
    let args = ["library", "delete", ITEM, "--allow-missing"];
    let (request, output) = exchange(VOID, &args);
    assert_success(&output, &args);

    assert_eq!(
        request_line(&request),
        "DELETE /api/v1/drives/items/sc-a:inode-b?allow_missing=true HTTP/1.1"
    );
}

#[test]
fn versions_lists_newest_first_with_paging_in_the_query() {
    let args = [
        "library",
        "versions",
        ITEM,
        "--page-size",
        "2",
        "--continuation-token",
        "tok",
    ];
    let (request, output) = exchange(
        r#"{"success":true,"data":{"items":[{"version":3,"size":10,"name":"a.pdf"},{"version":"rev-2","name":null}],"continuation_token":"next"}}"#,
        &args,
    );
    let stdout = assert_success(&output, &args);
    assert_eq!(
        request_line(&request),
        "GET /api/v1/drives/items/sc-a:inode-b/versions?page_size=2&continuation_token=tok HTTP/1.1"
    );
    let printed: Value = serde_json::from_str(&stdout).expect("stdout JSON");
    assert_eq!(printed["items"][0]["version"], "3");
    assert_eq!(printed["items"][1]["version"], "rev-2");
    assert_eq!(printed["continuation_token"], "next");
}

#[test]
fn overwrite_refuses_a_blank_name_before_any_request() {
    let home = crate::common::temp_home();
    let args = ["library", "overwrite", ITEM, "x.bin", "--name", " "];
    let err = crate::common::assert_failure(&crate::common::run(&home, &args), &args);
    assert!(err.contains("--name"), "{err}");
    let _ = std::fs::remove_dir_all(&home);
}
