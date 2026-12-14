//! Library API (`/api/v1/drives/*`).
//!
//! The Library is MemoryLake's unified file system. Items are addressed by
//! opaque `item_id` (`<space>:<inode>`); the alias [`ROOT_ALIAS`] stands in for
//! the workspace root.
//!
//! Note that this family sits at `/api/v1`, unlike the workspace endpoints at
//! `/api/v3`.

mod access;
mod create;
mod delete;
mod get;
mod list;
mod paths;
mod types;
mod upload;
mod xattrs;

pub use access::{
    AccessSubject, ItemAccess, MAX_REASON_CHARS, SubjectType, get_item_access, grant_item_access,
    revoke_item_access, set_item_inherit,
};
pub use create::{CreateFileRequest, CreateFolderRequest, PartETag, create_file, create_folder};
pub use delete::{
    MAX_BATCH_DELETE_ITEMS, delete_item, delete_item_with, delete_items, delete_items_with,
};
pub use get::get_item;
pub use list::{ItemList, ListChildrenParams, list_children};
pub use types::{
    CreatedItem, ITEM_TYPE_DIRECTORY, ITEM_TYPE_FILE, ITEM_TYPE_FOLDER, Item, NameConflictStrategy,
    ROOT_ALIAS,
};
pub use upload::{PartItem, UploadFileRequest, UploadSession, create_upload_session, upload_file};
pub use xattrs::{delete_xattrs, set_xattrs};
