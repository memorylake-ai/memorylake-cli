//! Item-level access control in the Library
//! (`/api/v1/drives/items/{item_id}/access` and `/inherit`).
//!
//! Who may do what to an item: access set on it directly plus what it
//! inherits from the folders above. Every call answers the item's access
//! after the change. When the change was made but could not be read back the
//! server still answers 200 with `access_unavailable: true` and no `entries`;
//! the change must not be sent again.
//!
//! Item aliases such as `MY_SPACE` are not accepted by these endpoints.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::Client;
use crate::error::{Error, Result};

use super::paths::{access_path, inherit_path};

/// Longest `reason` the server takes.
pub const MAX_REASON_CHARS: usize = 255;

/// Kind of grantee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectType {
    /// One member (`id` is the member's `principal_id`).
    Member,
    /// Everyone holding a role (`id` is the role `key`).
    Role,
    /// Everyone in an access group (`id` is the `group_id`).
    AccessGroup,
    /// Everyone on the team; carries no id.
    All,
}

impl SubjectType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Role => "role",
            Self::AccessGroup => "access_group",
            Self::All => "all",
        }
    }
}

/// Who access is granted to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccessSubject {
    /// Kind of grantee.
    #[serde(rename = "type")]
    pub subject_type: SubjectType,
    /// Id for every kind except [`SubjectType::All`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl AccessSubject {
    /// Build a subject, refusing combinations the server rejects: `all` takes
    /// no id, every other kind needs one.
    pub fn new(subject_type: SubjectType, id: Option<String>) -> Result<Self> {
        let id = id.filter(|id| !id.is_empty());
        match (subject_type, &id) {
            (SubjectType::All, Some(_)) => Err(Error::InvalidAccessSubject {
                reason: "`all` takes no id".to_string(),
            }),
            (SubjectType::All, None) => Ok(Self { subject_type, id }),
            (other, None) => Err(Error::InvalidAccessSubject {
                reason: format!("`{}` needs an id", other.as_str()),
            }),
            (_, Some(_)) => Ok(Self { subject_type, id }),
        }
    }
}

/// An item's access, as the server reports it.
///
/// `entries` and `capabilities` are kept as received so fields the server
/// adds later are not dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemAccess {
    /// The item's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// Each subject's access, direct first and then inherited. Absent when
    /// `access_unavailable` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Value>>,
    /// What the caller can do to the item's access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Value>,
    /// Set when the item is a space itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_type: Option<String>,
    /// Whether the item stops inheriting from its parent folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_inherit: Option<bool>,
    /// `true` when the change was made but could not be read back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_unavailable: Option<bool>,
}

fn check_reason(reason: Option<&str>) -> Result<()> {
    match reason {
        Some(reason) if reason.chars().count() > MAX_REASON_CHARS => {
            Err(Error::InvalidAccessSubject {
                reason: format!("reason is over {MAX_REASON_CHARS} characters"),
            })
        }
        _ => Ok(()),
    }
}

/// Who has access to an item (`GET .../access`).
pub fn get_item_access(client: &Client, item_id: &str) -> Result<ItemAccess> {
    client.get_data(&access_path(item_id), &[])
}

#[derive(Debug, Serialize)]
struct GrantBody<'a> {
    subject: &'a AccessSubject,
    granted: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

/// Give a subject the permissions in `granted` on an item (`PUT .../access`).
///
/// `granted` holds permission ids: packages (`pkg:memorylake:drive_item_read`,
/// `…_write`, `…_manage`), single actions (`memorylake:drive_item:read`,
/// `modify`, `add`, `delete`, `assign`), or both. Everything granted to that
/// subject directly on this item is **replaced**; other subjects and
/// inherited access are untouched. An empty list is refused locally.
pub fn grant_item_access(
    client: &Client,
    item_id: &str,
    subject: &AccessSubject,
    granted: &[String],
    reason: Option<&str>,
) -> Result<ItemAccess> {
    if granted.is_empty() {
        return Err(Error::InvalidAccessSubject {
            reason: "no permissions to grant; pass at least one".to_string(),
        });
    }
    check_reason(reason)?;
    client.put_data_with_headers(
        &access_path(item_id),
        &GrantBody {
            subject,
            granted,
            reason,
        },
        &[],
    )
}

/// Take away the access set directly on an item for a subject
/// (`DELETE .../access`). Inherited access stays; removing access that is
/// not there changes nothing. The subject and reason travel in the query
/// string, so put nothing sensitive in `reason`.
pub fn revoke_item_access(
    client: &Client,
    item_id: &str,
    subject: &AccessSubject,
    reason: Option<&str>,
) -> Result<ItemAccess> {
    check_reason(reason)?;
    let mut query = vec![("subject_type", subject.subject_type.as_str().to_string())];
    if let Some(id) = &subject.id {
        query.push(("subject_id", id.clone()));
    }
    if let Some(reason) = reason {
        query.push(("reason", reason.to_string()));
    }
    client.delete_data_with_query_and_headers(&access_path(item_id), &query, &[])
}

#[derive(Debug, Serialize)]
struct InheritBody<'a> {
    inherit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

/// Stop (`inherit: false`) or resume (`true`) an item inheriting access from
/// the folders above it (`PUT .../inherit`). Only callers with the drive
/// management permission can do this.
pub fn set_item_inherit(
    client: &Client,
    item_id: &str,
    inherit: bool,
    reason: Option<&str>,
) -> Result<ItemAccess> {
    check_reason(reason)?;
    client.put_data_with_headers(
        &inherit_path(item_id),
        &InheritBody { inherit, reason },
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{json_ok, one_shot_server};

    const ACCESS: &str = r#"{"success":true,"data":{"item_id":"sc-a:i","entries":[{"subject":{"type":"all"},"source":"direct"}],"capabilities":{"can_grant":true},"no_inherit":false}}"#;

    #[test]
    fn subject_rules() {
        assert!(AccessSubject::new(SubjectType::All, None).is_ok());
        assert!(AccessSubject::new(SubjectType::All, Some("x".into())).is_err());
        assert!(AccessSubject::new(SubjectType::Member, None).is_err());
        assert!(AccessSubject::new(SubjectType::Role, Some(String::new())).is_err());
        assert!(AccessSubject::new(SubjectType::Role, Some("tenant_member".into())).is_ok());
    }

    #[test]
    fn get_reads_the_access() {
        let (base, server) = one_shot_server(json_ok(ACCESS));
        let client = Client::new(base, "sk-test").unwrap();
        let access = get_item_access(&client, "sc-a:i").expect("get");
        let request = server.join().unwrap();
        assert!(
            request
                .head
                .starts_with("GET /api/v1/drives/items/sc-a:i/access "),
            "{}",
            request.head
        );
        assert_eq!(access.entries.unwrap().len(), 1);
        assert_eq!(access.no_inherit, Some(false));
    }

    #[test]
    fn grant_puts_subject_and_permissions() {
        let (base, server) = one_shot_server(json_ok(ACCESS));
        let client = Client::new(base, "sk-test").unwrap();
        let subject = AccessSubject::new(SubjectType::Member, Some("7f3c2a".into())).unwrap();
        grant_item_access(
            &client,
            "sc-a:i",
            &subject,
            &["pkg:memorylake:drive_item_read".to_string()],
            Some("because"),
        )
        .expect("grant");
        let request = server.join().unwrap();
        assert!(
            request
                .head
                .starts_with("PUT /api/v1/drives/items/sc-a:i/access ")
        );
        assert_eq!(
            request.body,
            br#"{"subject":{"type":"member","id":"7f3c2a"},"granted":["pkg:memorylake:drive_item_read"],"reason":"because"}"#
        );
    }

    #[test]
    fn grant_refuses_an_empty_list_without_a_request() {
        let client = Client::new("http://127.0.0.1:1", "sk-test").unwrap();
        let subject = AccessSubject::new(SubjectType::All, None).unwrap();
        assert!(grant_item_access(&client, "sc-a:i", &subject, &[], None).is_err());
    }

    #[test]
    fn revoke_sends_the_subject_in_the_query() {
        let (base, server) = one_shot_server(json_ok(ACCESS));
        let client = Client::new(base, "sk-test").unwrap();
        let subject = AccessSubject::new(SubjectType::AccessGroup, Some("g1".into())).unwrap();
        revoke_item_access(&client, "sc-a:i", &subject, None).expect("revoke");
        let request = server.join().unwrap();
        assert!(
            request.head.starts_with(
                "DELETE /api/v1/drives/items/sc-a:i/access?subject_type=access_group&subject_id=g1 "
            ),
            "{}",
            request.head
        );
    }

    #[test]
    fn inherit_puts_the_flag() {
        let (base, server) = one_shot_server(json_ok(ACCESS));
        let client = Client::new(base, "sk-test").unwrap();
        set_item_inherit(&client, "sc-a:i", false, None).expect("inherit");
        let request = server.join().unwrap();
        assert!(
            request
                .head
                .starts_with("PUT /api/v1/drives/items/sc-a:i/inherit ")
        );
        assert_eq!(request.body, br#"{"inherit":false}"#);
    }

    #[test]
    fn long_reason_is_refused() {
        let client = Client::new("http://127.0.0.1:1", "sk-test").unwrap();
        let long = "x".repeat(MAX_REASON_CHARS + 1);
        assert!(set_item_inherit(&client, "sc-a:i", true, Some(&long)).is_err());
    }
}
