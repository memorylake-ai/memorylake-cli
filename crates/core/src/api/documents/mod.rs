//! Project documents v3 API
//! (`/api/v3/workspaces/{id}/projects/{id}/memories/documents`).
//!
//! A document is a Library file that has been imported into a project and
//! indexed for semantic search and memory extraction. Files must already exist
//! in the Library — see [`library`](crate::api::library) for putting them
//! there.
//!
//! Importing is **asynchronous**. [`import_documents`] returns once the server
//! accepts the batch; each document then moves through `pending` / `running`
//! to `okay` or `error`, observable only through [`get_document`] or
//! [`list_documents`].

mod by_drive_items;
mod delete;
mod download;
mod get;
mod graph;
mod import;
mod inspect;
mod list;
mod path;
mod reload;
mod types;

pub use by_drive_items::{
    BY_DRIVE_ITEMS_MAX, DriveItemDocument, DriveItemDocuments, FindDocumentsByDriveItemsRequest,
    find_documents_by_drive_items,
};
pub use delete::{DeleteDocumentsRequest, delete_documents};
pub use download::download_document;
pub use get::get_document;
pub use graph::{
    ListGraphChildrenParams, get_document_graph, get_graph_node, get_graph_schema,
    list_graph_children,
};
pub use import::{DriveItemSelection, ImportDocumentsRequest, import_documents};
pub use inspect::{
    DocumentInspection, INSPECT_MAX_DOCUMENTS, InspectDocumentsRequest, InspectedDocument,
    inspect_documents,
};
pub use list::{DocumentList, ListDocumentsParams, list_documents};
pub use reload::reload_document;
pub use types::{
    DOCUMENT_STATUS_ERROR, DOCUMENT_STATUS_OKAY, DOCUMENT_STATUS_PENDING, DOCUMENT_STATUS_RUNNING,
    Document, DocumentUsage, DriveItem, IMPORT_RESULT_DUPLICATE, IMPORT_RESULT_FAILED,
    IMPORT_RESULT_SUCCESS, ImportDetail, ImportOutcome, is_terminal_status,
};
