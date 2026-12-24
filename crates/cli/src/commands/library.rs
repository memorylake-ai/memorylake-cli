//! `memorylake library` / `lib` commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use memorylake_core::api::library::{
    AccessSubject, CreateFolderRequest, ListChildrenParams, ListVersionsParams,
    MAX_BATCH_DELETE_ITEMS, NameConflictStrategy, ROOT_ALIAS, SubjectType, UploadFileRequest,
    create_folder, delete_item_with, delete_items_with, delete_xattrs, get_item, get_item_access,
    grant_item_access, list_children, list_item_versions, overwrite_file, revoke_item_access,
    set_item_inherit, set_xattrs, upload_file,
};
use memorylake_core::{Client, Paths, ResolveOverrides, resolve};

use super::parse_string_map;
use super::search::{IdList, parse_id_list};

/// Library subcommands.
#[derive(Debug, Subcommand)]
pub enum LibraryCommand {
    /// Show a file or folder.
    Get {
        /// Item id, or `MY_SPACE` for the workspace root.
        item_id: String,
    },
    /// List the contents of a folder.
    List {
        /// Folder item id, or `MY_SPACE` for the workspace root.
        #[arg(default_value = ROOT_ALIAS)]
        item_id: String,
        /// Number of items per page (the API accepts 1–50).
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
        /// Extended-attribute keys to include on each item (comma-separated).
        /// `x_attrs` then holds those keys only, instead of the server's
        /// default set.
        #[arg(long, value_name = "KEYS", value_parser = parse_id_list)]
        xattr_keys: Option<IdList>,
    },
    /// Create a folder.
    Mkdir {
        /// Folder name.
        name: String,
        /// Parent folder item id.
        #[arg(long, default_value = ROOT_ALIAS)]
        parent: String,
        /// What to do if the name is taken. Folders accept only
        /// `rename` and `deny`.
        #[arg(long = "on-conflict", value_enum)]
        on_conflict: Option<ConflictStrategyArg>,
        /// Extended attributes to create the folder with, as a non-empty
        /// JSON object of strings, e.g. '{"team":"core"}'.
        #[arg(long, value_name = "JSON", value_parser = parse_xattrs_to_set)]
        xattrs: Option<BTreeMap<String, String>>,
    },
    /// Upload a local file.
    Upload {
        /// Local file to upload.
        file: PathBuf,
        /// Destination folder item id.
        #[arg(long, default_value = ROOT_ALIAS)]
        parent: String,
        /// Name to store it under (defaults to the local file name).
        #[arg(long)]
        name: Option<String>,
        /// What to do if the name is taken.
        #[arg(long = "on-conflict", value_enum)]
        on_conflict: Option<ConflictStrategyArg>,
        /// Extended attributes to create the file with, as a non-empty
        /// JSON object of strings, e.g. '{"team":"core"}'.
        #[arg(long, value_name = "JSON", value_parser = parse_xattrs_to_set)]
        xattrs: Option<BTreeMap<String, String>>,
    },
    /// List a file's versions, newest first.
    ///
    /// Only files have versions, and only some storages keep them. Give a
    /// version exactly as listed to `project document import --at`.
    Versions {
        /// File item id.
        item_id: String,
        /// Number of items per page (the API accepts 1–50).
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
    },
    /// Replace a file's content with a local file.
    ///
    /// The file keeps its id. When the bytes differ it gets a new version;
    /// when they are the same nothing is added. Documents that follow the
    /// file are processed again; documents kept at a version stay as they are.
    Overwrite {
        /// File item id.
        item_id: String,
        /// Local file holding the new content.
        file: PathBuf,
        /// Rename the file to this in the same step.
        #[arg(long, value_parser = super::parse_non_blank)]
        name: Option<String>,
    },
    /// Set or remove extended attributes on a file or folder.
    Xattr {
        #[command(subcommand)]
        command: XattrCommand,
    },
    /// Delete one or more files or folders.
    ///
    /// Deleting a folder recursively removes everything inside it. This is
    /// irreversible and is not confirmed. Several ids (up to 100) go in one
    /// batch request; if one cannot be deleted the batch stops there, so
    /// check the rest with `library get` before retrying.
    Delete {
        /// Item id(s) to delete.
        #[arg(required = true, value_name = "ITEM_ID")]
        item_ids: Vec<String>,
        /// Treat an item that is not there (already deleted, never existed)
        /// as success, so a delete whose answer was lost can be retried.
        #[arg(long)]
        allow_missing: bool,
    },
    /// Manage who can access a file or folder.
    ///
    /// Needs item permissions to be on for the workspace's deployment.
    /// Item aliases such as `MY_SPACE` are not accepted.
    Access {
        #[command(subcommand)]
        command: AccessCommand,
    },
}

/// Who an access change applies to.
#[derive(Debug, clap::Args)]
pub struct SubjectArgs {
    /// Kind of grantee.
    #[arg(long = "subject-type", value_enum)]
    subject_type: SubjectTypeArg,
    /// Member `principal_id`, role key (`tenant_member`, …) or access group
    /// id. Omit for `all`.
    #[arg(long = "subject-id")]
    subject_id: Option<String>,
}

impl SubjectArgs {
    fn into_subject(self) -> Result<AccessSubject> {
        Ok(AccessSubject::new(
            self.subject_type.into(),
            self.subject_id,
        )?)
    }
}

/// CLI spelling of the grantee kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SubjectTypeArg {
    /// One member.
    Member,
    /// Everyone holding a role.
    Role,
    /// Everyone in an access group.
    AccessGroup,
    /// Everyone on the team (the whole team; `role tenant_member` leaves out
    /// owners, administrators and custom roles).
    All,
}

impl From<SubjectTypeArg> for SubjectType {
    fn from(value: SubjectTypeArg) -> Self {
        match value {
            SubjectTypeArg::Member => Self::Member,
            SubjectTypeArg::Role => Self::Role,
            SubjectTypeArg::AccessGroup => Self::AccessGroup,
            SubjectTypeArg::All => Self::All,
        }
    }
}

/// `library access` subcommands.
#[derive(Debug, Subcommand)]
pub enum AccessCommand {
    /// Show who has access to an item, and what you can change.
    Get {
        /// Item id.
        item_id: String,
    },
    /// Grant a subject permissions on an item.
    ///
    /// REPLACES everything granted to that subject directly on the item;
    /// other subjects and inherited access are untouched. Permission ids:
    /// `pkg:memorylake:drive_item_read|write|manage`, or single actions
    /// `memorylake:drive_item:read|modify|add|delete|assign`.
    Grant {
        /// Item id.
        item_id: String,
        #[command(flatten)]
        subject: SubjectArgs,
        /// Permission ids to grant (comma-separated).
        #[arg(long, value_name = "IDS", value_parser = parse_id_list)]
        granted: IdList,
        /// Why, for the record (at most 255 characters).
        #[arg(long)]
        reason: Option<String>,
    },
    /// Remove the access set directly on an item for a subject.
    ///
    /// Inherited access stays. The reason is sent in the URL: put nothing
    /// sensitive in it.
    Revoke {
        /// Item id.
        item_id: String,
        #[command(flatten)]
        subject: SubjectArgs,
        /// Why, for the operation log (at most 255 characters).
        #[arg(long)]
        reason: Option<String>,
    },
    /// Stop or resume an item inheriting access from its parent folder.
    ///
    /// Only callers with the drive management permission can do this.
    Inherit {
        /// Item id.
        item_id: String,
        /// `false` stops inheriting, `true` resumes.
        #[arg(long, action = clap::ArgAction::Set, value_name = "BOOL")]
        inherit: bool,
        /// Why, for the record (at most 255 characters).
        #[arg(long)]
        reason: Option<String>,
    },
}

/// `library xattr` subcommands.
///
/// Server-managed keys (`x_source`, `x_thumbnail_uri`, …) cannot be changed:
/// the server accepts the request and leaves them as they were. System
/// folders such as `MY_SPACE` refuse changes outright.
#[derive(Debug, Subcommand)]
pub enum XattrCommand {
    /// Add or overwrite extended attributes.
    ///
    /// Merges: only the keys given are written, every other attribute is
    /// left as it was. Read them back with `library get`.
    Set {
        /// Item id of the file or folder.
        item_id: String,
        /// Attributes as a non-empty JSON object of strings,
        /// e.g. '{"team":"core"}'.
        #[arg(long, value_name = "JSON", value_parser = parse_xattrs_to_set)]
        attrs: BTreeMap<String, String>,
    },
    /// Remove extended attributes by key.
    ///
    /// Irreversible and not confirmed. A key the item does not carry is
    /// ignored.
    Delete {
        /// Item id of the file or folder.
        item_id: String,
        /// Keys to remove (comma-separated). A key containing a comma cannot
        /// be named.
        #[arg(long, value_name = "KEYS", value_parser = parse_id_list)]
        keys: IdList,
    },
}

/// `--attrs` for `xattr set` and `--xattrs` for `mkdir`/`upload`: a string
/// map with at least one entry, since the server rejects an empty one.
fn parse_xattrs_to_set(raw: &str) -> std::result::Result<BTreeMap<String, String>, String> {
    let attrs = parse_string_map(raw)?;
    if attrs.is_empty() {
        return Err("must name at least one attribute".to_string());
    }
    Ok(attrs)
}

/// CLI spelling of the server's name-conflict strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ConflictStrategyArg {
    /// Append a `_N` suffix. Server default.
    Rename,
    /// Fail with a conflict error.
    Deny,
    /// Files only: replace content, keeping the same item id.
    Overwrite,
    /// Files only: delete and recreate, yielding a new item id.
    Replace,
}

impl From<ConflictStrategyArg> for NameConflictStrategy {
    fn from(value: ConflictStrategyArg) -> Self {
        match value {
            ConflictStrategyArg::Rename => Self::Rename,
            ConflictStrategyArg::Deny => Self::Deny,
            ConflictStrategyArg::Overwrite => Self::Overwrite,
            ConflictStrategyArg::Replace => Self::Replace,
        }
    }
}

/// Execute a `library` subcommand.
pub fn run(
    command: LibraryCommand,
    profile: Option<String>,
    base_url: Option<String>,
) -> Result<()> {
    let paths = Paths::default_home().context("resolve MemoryLake config paths")?;
    let runtime = resolve(&paths, &ResolveOverrides { profile, base_url })
        .context("resolve API credentials")?;
    let client = Client::new(&runtime.base_url, &runtime.api_key).context("build API client")?;

    match command {
        LibraryCommand::Get { item_id } => {
            let data = get_item(&client, &item_id).context("get library item")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::List {
            item_id,
            page_size,
            continuation_token,
            xattr_keys,
        } => {
            let data = list_children(
                &client,
                &item_id,
                &ListChildrenParams {
                    page_size,
                    continuation_token,
                    with_xattr_keys: xattr_keys.map(|keys| keys.0),
                },
            )
            .context("list library items")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Mkdir {
            name,
            parent,
            on_conflict,
            xattrs,
        } => {
            let data = create_folder(
                &client,
                &CreateFolderRequest {
                    parent_item_id: parent,
                    name,
                    name_conflict_strategy: on_conflict.map(Into::into),
                    x_attrs: xattrs,
                },
            )
            .context("create library folder")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Upload {
            file,
            parent,
            name,
            on_conflict,
            xattrs,
        } => {
            let name = match name {
                Some(name) => name,
                None => default_upload_name(&file)?,
            };
            let data = upload_file(
                &client,
                &UploadFileRequest {
                    source: file,
                    parent_item_id: parent,
                    name,
                    name_conflict_strategy: on_conflict.map(Into::into),
                    x_attrs: xattrs,
                },
            )
            .context("upload file to library")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Versions {
            item_id,
            page_size,
            continuation_token,
        } => {
            let data = list_item_versions(
                &client,
                &item_id,
                &ListVersionsParams {
                    page_size,
                    continuation_token,
                },
            )
            .with_context(|| format!("list versions of `{item_id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Overwrite {
            item_id,
            file,
            name,
        } => {
            let data = overwrite_file(&client, &item_id, &file, name.as_deref())
                .with_context(|| format!("overwrite the content of `{item_id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Xattr {
            command: XattrCommand::Set { item_id, attrs },
        } => {
            set_xattrs(&client, &item_id, &attrs)
                .with_context(|| format!("set extended attributes on `{item_id}`"))?;
            let keys: Vec<&str> = attrs.keys().map(String::as_str).collect();
            println!(
                "Set {} extended attribute(s) on `{item_id}`: {}",
                keys.len(),
                keys.join(", ")
            );
        }
        LibraryCommand::Xattr {
            command: XattrCommand::Delete { item_id, keys },
        } => {
            delete_xattrs(&client, &item_id, &keys.0)
                .with_context(|| format!("delete extended attributes from `{item_id}`"))?;
            println!(
                "Deleted extended attribute(s) {} from `{item_id}`",
                keys.0.join(", ")
            );
        }
        LibraryCommand::Access { command } => {
            let data = match command {
                AccessCommand::Get { item_id } => {
                    get_item_access(&client, &item_id).context("get library item access")?
                }
                AccessCommand::Grant {
                    item_id,
                    subject,
                    granted,
                    reason,
                } => grant_item_access(
                    &client,
                    &item_id,
                    &subject.into_subject()?,
                    &granted.0,
                    reason.as_deref(),
                )
                .context("grant library item access")?,
                AccessCommand::Revoke {
                    item_id,
                    subject,
                    reason,
                } => revoke_item_access(
                    &client,
                    &item_id,
                    &subject.into_subject()?,
                    reason.as_deref(),
                )
                .context("revoke library item access")?,
                AccessCommand::Inherit {
                    item_id,
                    inherit,
                    reason,
                } => set_item_inherit(&client, &item_id, inherit, reason.as_deref())
                    .context("set library item inheritance")?,
            };
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        LibraryCommand::Delete {
            item_ids,
            allow_missing,
        } => match item_ids.as_slice() {
            [item_id] => {
                delete_item_with(&client, item_id, allow_missing).context("delete library item")?;
                println!("Deleted item `{item_id}`");
            }
            ids => {
                if ids.len() > MAX_BATCH_DELETE_ITEMS {
                    bail!(
                        "cannot delete {} items at once; the limit is {MAX_BATCH_DELETE_ITEMS}",
                        ids.len()
                    );
                }
                delete_items_with(&client, ids, allow_missing).context("delete library items")?;
                println!("Deleted {} items: {}", ids.len(), ids.join(", "));
            }
        },
    }

    Ok(())
}

/// Derive the Library name from a local path.
fn default_upload_name(file: &Path) -> Result<String> {
    match file.file_name().and_then(|name| name.to_str()) {
        Some(name) if !name.is_empty() => Ok(name.to_string()),
        // `..`, a bare `/`, or a non-UTF-8 name: the user has to say what to
        // call it rather than us inventing something.
        _ => bail!(
            "cannot derive a name from `{}`; pass --name",
            file.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_name_defaults_to_the_local_file_name() {
        assert_eq!(
            default_upload_name(Path::new("/tmp/reports/q4.pdf")).unwrap(),
            "q4.pdf"
        );
        assert_eq!(default_upload_name(Path::new("q4.pdf")).unwrap(), "q4.pdf");
    }

    #[test]
    fn upload_name_requires_an_override_when_undecidable() {
        let err = default_upload_name(Path::new("..")).expect_err("`..` has no file name");
        assert!(err.to_string().contains("--name"));
    }

    #[test]
    fn conflict_strategy_arg_maps_onto_the_core_enum() {
        assert_eq!(
            NameConflictStrategy::from(ConflictStrategyArg::Overwrite),
            NameConflictStrategy::Overwrite
        );
        assert_eq!(
            NameConflictStrategy::from(ConflictStrategyArg::Deny),
            NameConflictStrategy::Deny
        );
    }
}
