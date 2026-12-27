//! CLI subcommands for provenance-linked reader **Highlights, Notes, Quotes, and Bookmarks**
//! (`ga-library note {add|list|delete}`).

use std::path::Path;

use clap::{Args, Subcommand};
use ga_library_core::{
    AnnotationColor, AnnotationFilter, AnnotationInput, AnnotationKind, LibraryStore,
};
use serde_json::json;

use crate::{Outcome, fail, ok};

/// Boxed arguments for `note add` (`MEM-ALLOC-003`).
#[derive(Debug, Args)]
pub(crate) struct NoteAddArgs {
    /// Catalog item ID (`blake3:...`) or unambiguous prefix.
    pub(crate) item_id: String,
    /// Annotation kind (`highlight`, `note`, `bookmark`, `quote`).
    #[arg(long, default_value = "highlight")]
    pub(crate) kind: String,
    /// Ink color (`amber`, `brass`, `sage`, `terracotta`, `slate`).
    #[arg(long, default_value = "amber")]
    pub(crate) color: String,
    /// Optional exact `page://<doc>/p<N>` URI.
    #[arg(long)]
    pub(crate) page_uri: Option<String>,
    /// Optional 1-based page number.
    #[arg(long)]
    pub(crate) page: Option<usize>,
    /// Optional EPUB CFI or reader anchor.
    #[arg(long)]
    pub(crate) cfi: Option<String>,
    /// Highlighted or quoted passage text.
    #[arg(long)]
    pub(crate) quote: Option<String>,
    /// Reader marginalia commentary.
    #[arg(long)]
    pub(crate) note: Option<String>,
    /// Repeatable tags (`--tag research --tag architecture`).
    #[arg(long)]
    pub(crate) tag: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum NoteAction {
    /// Add a provenance-linked highlight, marginalia note, quote, or bookmark.
    Add(Box<NoteAddArgs>),
    /// List persisted reader annotations with optional filters.
    List {
        /// Filter by catalog item ID or prefix.
        #[arg(long)]
        item: Option<String>,
        /// Filter by kind (`highlight`, `note`, `bookmark`, `quote`).
        #[arg(long)]
        kind: Option<String>,
        /// Filter by tag.
        #[arg(long)]
        tag: Option<String>,
        /// Case-insensitive substring query across quote, note, URI, CFI, and tags.
        #[arg(long)]
        query: Option<String>,
        /// Scope to items held in one Reading Bag.
        #[arg(long)]
        bag: Option<String>,
    },
    /// Delete one persisted annotation by exact `ann:...` ID.
    Delete {
        /// Exact annotation identifier (`ann:...`).
        annotation_id: String,
    },
}

pub(crate) fn run_note(home: &Path, action: &NoteAction) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("note", err.to_string()),
    };
    match action {
        NoteAction::Add(args) => {
            let NoteAddArgs {
                item_id,
                kind,
                color,
                page_uri,
                page,
                cfi,
                quote,
                note,
                tag,
            } = args.as_ref();
            let Some(parsed_kind) = AnnotationKind::parse_name(kind) else {
                return fail(
                    "note add",
                    format!("unknown kind '{kind}' (expected highlight|note|bookmark|quote)"),
                );
            };
            let Some(parsed_color) = AnnotationColor::parse_name(color) else {
                return fail(
                    "note add",
                    format!("unknown color '{color}' (expected amber|brass|sage|terracotta|slate)"),
                );
            };
            match store.add_annotation(AnnotationInput {
                item_id: item_id.clone(),
                kind: parsed_kind,
                color: parsed_color,
                page_uri: page_uri.clone(),
                page_number: *page,
                cfi: cfi.clone(),
                char_start: None,
                char_end: None,
                quote: quote.clone(),
                note: note.clone(),
                tags: tag.clone(),
            }) {
                Ok(rec) => ok(
                    "note add",
                    json!({ "annotation": rec }),
                    format!(
                        "Saved {} {} on {}",
                        rec.kind.wire_name(),
                        rec.annotation_id,
                        rec.page_uri.as_deref().unwrap_or(rec.item_id.as_str())
                    ),
                ),
                Err(err) => fail("note add", err.to_string()),
            }
        }
        NoteAction::List {
            item,
            kind,
            tag,
            query,
            bag,
        } => {
            let parsed_kind = match kind.as_deref() {
                Some(raw) => match AnnotationKind::parse_name(raw) {
                    Some(k) => Some(k),
                    None => {
                        return fail(
                            "note list",
                            format!(
                                "unknown kind '{raw}' (expected highlight|note|bookmark|quote)"
                            ),
                        );
                    }
                },
                None => None,
            };
            let filter = AnnotationFilter {
                item_id: item.clone(),
                kind: parsed_kind,
                tag: tag.clone(),
                query: query.clone(),
                reading_bag: bag.clone(),
            };
            match store.list_annotations(&filter) {
                Ok(rows) => {
                    let human = if rows.is_empty() {
                        "0 annotations matched".to_string()
                    } else {
                        rows.iter()
                            .map(|r| {
                                let loc = r.page_uri.as_deref().unwrap_or(r.item_id.as_str());
                                let body = r
                                    .note
                                    .as_deref()
                                    .or(r.quote.as_deref())
                                    .unwrap_or("(bookmark)");
                                format!(
                                    "{} [{}] ({loc}): {body}",
                                    r.annotation_id,
                                    r.kind.wire_name()
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    ok(
                        "note list",
                        json!({ "count": rows.len(), "annotations": rows }),
                        human,
                    )
                }
                Err(err) => fail("note list", err.to_string()),
            }
        }
        NoteAction::Delete { annotation_id } => match store.delete_annotation(annotation_id) {
            Ok(deleted) => ok(
                "note delete",
                json!({ "annotation_id": annotation_id, "deleted": deleted }),
                if deleted {
                    format!("Deleted annotation {annotation_id}")
                } else {
                    format!("Annotation {annotation_id} not found")
                },
            ),
            Err(err) => fail("note delete", err.to_string()),
        },
    }
}
