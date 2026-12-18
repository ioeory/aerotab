use crate::{
    ai::{terminal, ContextItem, ExposedTool, ToolCall},
    commands::{AppState, SessionChannel},
    core::session_manager::SessionId,
    notes,
    profile::{Profile, ProfileKind},
};
use serde_json::{json, Value};
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_APPEND_BYTES: usize = 256 * 1024;
const MAX_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;
const MAX_LIST_NOTES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SelectedNote {
    pub id: String,
    pub title: String,
}

pub(super) fn selected_notes(context: &[ContextItem]) -> Vec<SelectedNote> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in context {
        if item.kind == "notes" && !item.id.trim().is_empty() && seen.insert(item.id.clone()) {
            out.push(SelectedNote {
                id: item.id.clone(),
                title: item.label.clone(),
            });
        }
    }
    out
}

pub(super) async fn notes_available(state: &AppState) -> bool {
    state.notes.lock().await.is_some() || state.data_dir.lock().await.is_some()
}

pub(super) fn tools_for(selected: &[SelectedNote], available: bool) -> Vec<ExposedTool> {
    if !available && selected.is_empty() {
        return Vec::new();
    }
    let mut tools = Vec::new();

    if available {
        tools.push(ExposedTool {
            alias: "note_list".into(),
            client: "builtin_notes".into(),
            name: "note_list".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "maxLength": 256 }
                },
                "additionalProperties": false
            }),
            description: "List saved notes metadata (id, title, tags, profileIds; no body) so you can locate an existing note before appending, updating, or linking it to a machine.".into(),
            revision: None,
        });

        let create_schema = json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 256 },
                "markdown": { "type": "string", "maxLength": MAX_MARKDOWN_BYTES },
                "tags": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1, "maxLength": 128 },
                    "maxItems": 100
                },
                "profileIds": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1, "maxLength": 128 },
                    "maxItems": 64
                },
                "profileNames": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1, "maxLength": 256 },
                    "maxItems": 64
                },
                "linkBoundTerminal": { "type": "boolean" },
                "parentId": { "type": ["string", "null"] }
            },
            "required": ["title", "markdown"],
            "additionalProperties": false
        });
        tools.push(ExposedTool {
            alias: "note_create".into(),
            client: "builtin_notes".into(),
            name: "note_create".into(),
            schema: create_schema,
            description: "Create a new Markdown note in AeroTab. Set linkBoundTerminal: true to automatically link the note to the bound SSH terminal's saved host profile (recommended when saving notes about the current machine), or pass profileIds/profileNames. The application will show exact-call approval BEFORE saving.".into(),
            revision: None,
        });
    }

    let note_id_required = selected.len() != 1;
    let suffix = if selected.len() == 1 {
        " If noteId is omitted, targets the single selected note."
    } else {
        " Pass noteId (from selected context or note_list)."
    };

    let append_required = if note_id_required {
        json!(["noteId", "content"])
    } else {
        json!(["content"])
    };
    let append_schema = json!({
        "type": "object",
        "properties": {
            "noteId": { "type": "string" },
            "content": { "type": "string", "minLength": 1, "maxLength": MAX_APPEND_BYTES }
        },
        "required": append_required,
        "additionalProperties": false
    });

    let update_required = if note_id_required {
        json!(["noteId"])
    } else {
        json!([])
    };
    let update_schema = json!({
        "type": "object",
        "properties": {
            "noteId": { "type": "string" },
            "markdown": { "type": "string", "maxLength": MAX_MARKDOWN_BYTES },
            "title": { "type": "string", "minLength": 1, "maxLength": 256 },
            "tags": {
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 128 },
                "maxItems": 100
            },
            "profileIds": {
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 128 },
                "maxItems": 64
            },
            "profileNames": {
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 256 },
                "maxItems": 64
            },
            "linkBoundTerminal": { "type": "boolean" }
        },
        "required": update_required,
        "additionalProperties": false
    });

    tools.push(ExposedTool {
        alias: "note_append".into(),
        client: "builtin_notes".into(),
        name: "note_append".into(),
        schema: append_schema,
        description: format!(
            "Append Markdown content to the end of an existing note. The application will show exact-call approval BEFORE saving.{suffix}"
        ),
        revision: None,
    });
    tools.push(ExposedTool {
        alias: "note_update".into(),
        client: "builtin_notes".into(),
        name: "note_update".into(),
        schema: update_schema,
        description: format!(
            "Update an existing note's Markdown content, title, tags, and/or linked host profiles. markdown is optional when only updating metadata or linking to a machine (set linkBoundTerminal: true to link to the currently bound SSH terminal's host profile without rewriting markdown). The application will show exact-call approval BEFORE saving.{suffix}"
        ),
        revision: None,
    });
    tools
}

enum NoteAction {
    List {
        query: Option<String>,
    },
    Create {
        title: String,
        markdown: String,
        tags: Vec<String>,
        profile_ids: Vec<String>,
        profile_names: Vec<String>,
        link_bound_terminal: bool,
        parent_id: Option<String>,
    },
    Append {
        note_id: String,
        content: String,
    },
    Update {
        note_id: String,
        markdown: Option<String>,
        title: Option<String>,
        tags: Option<Vec<String>>,
        profile_ids: Option<Vec<String>>,
        profile_names: Option<Vec<String>>,
        link_bound_terminal: bool,
    },
}

fn parse_string_list(
    args: &Value,
    field: &str,
    max_items: usize,
    max_len: usize,
) -> Result<Option<Vec<String>>, String> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) if arr.len() <= max_items => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| format!("Invalid {field}"))?;
                let trimmed = s.trim();
                if trimmed.is_empty() || trimmed.len() > max_len {
                    return Err(format!("Invalid {field}"));
                }
                out.push(trimmed.to_string());
            }
            Ok(Some(out))
        }
        _ => Err(format!("Invalid {field}")),
    }
}

fn resolve_note_id(
    selected: &[SelectedNote],
    args: &Value,
    allow_any_saved: bool,
) -> Result<String, String> {
    if let Some(raw) = args.get("noteId") {
        let id = raw
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or("Invalid noteId")?;
        if allow_any_saved || selected.iter().any(|n| n.id == id) {
            return Ok(id.to_string());
        }
        return Err("Requested note is not selected in this conversation".into());
    }
    if selected.len() == 1 {
        Ok(selected[0].id.clone())
    } else if selected.is_empty() {
        Err("Specify noteId (use note_list to find saved note IDs)".into())
    } else {
        Err("Multiple notes are selected; specify noteId".into())
    }
}

fn parse_action(
    selected: &[SelectedNote],
    allow_any_saved: bool,
    call: &ToolCall,
) -> Result<NoteAction, String> {
    if !call.arguments.is_object() {
        return Err("Invalid note tool arguments".into());
    }
    match call.name.as_str() {
        "note_list" => {
            let query = call
                .arguments
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            Ok(NoteAction::List { query })
        }
        "note_create" => {
            let title = call
                .arguments
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or("title is required")?
                .to_string();
            let markdown = call
                .arguments
                .get("markdown")
                .and_then(Value::as_str)
                .ok_or("markdown is required")?;
            if markdown.len() > MAX_MARKDOWN_BYTES {
                return Err("markdown exceeds maximum note size".into());
            }
            let tags = parse_string_list(&call.arguments, "tags", 100, 128)?.unwrap_or_default();
            let profile_ids =
                parse_string_list(&call.arguments, "profileIds", 64, 128)?.unwrap_or_default();
            let profile_names =
                parse_string_list(&call.arguments, "profileNames", 64, 256)?.unwrap_or_default();
            let link_bound_terminal = call
                .arguments
                .get("linkBoundTerminal")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let parent_id = match call.arguments.get("parentId") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 128 => {
                    Some(s.trim().to_string())
                }
                _ => return Err("Invalid parentId".into()),
            };
            Ok(NoteAction::Create {
                title,
                markdown: markdown.to_string(),
                tags,
                profile_ids,
                profile_names,
                link_bound_terminal,
                parent_id,
            })
        }
        "note_append" => {
            let note_id = resolve_note_id(selected, &call.arguments, allow_any_saved)?;
            let content = call
                .arguments
                .get("content")
                .and_then(Value::as_str)
                .ok_or("content is required")?;
            if content.trim().is_empty() {
                return Err("content must not be empty".into());
            }
            if content.len() > MAX_APPEND_BYTES {
                return Err("content exceeds maximum append size".into());
            }
            Ok(NoteAction::Append {
                note_id,
                content: content.to_string(),
            })
        }
        "note_update" => {
            let note_id = resolve_note_id(selected, &call.arguments, allow_any_saved)?;
            let markdown = match call.arguments.get("markdown") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.len() <= MAX_MARKDOWN_BYTES => Some(s.clone()),
                _ => return Err("Invalid markdown".into()),
            };
            let title = match call.arguments.get("title") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 256 => {
                    Some(s.trim().to_string())
                }
                _ => return Err("Invalid title".into()),
            };
            let tags = parse_string_list(&call.arguments, "tags", 100, 128)?;
            let profile_ids = parse_string_list(&call.arguments, "profileIds", 64, 128)?;
            let profile_names = parse_string_list(&call.arguments, "profileNames", 64, 256)?;
            let link_bound_terminal = call
                .arguments
                .get("linkBoundTerminal")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if markdown.is_none()
                && title.is_none()
                && tags.is_none()
                && profile_ids.is_none()
                && profile_names.is_none()
                && !link_bound_terminal
            {
                return Err(
                    "Provide at least one field to update (markdown, title, tags, profileIds, profileNames, or linkBoundTerminal)"
                        .into(),
                );
            }
            Ok(NoteAction::Update {
                note_id,
                markdown,
                title,
                tags,
                profile_ids,
                profile_names,
                link_bound_terminal,
            })
        }
        _ => Err("Unknown note tool".into()),
    }
}

fn append_markdown(existing: &str, addition: &str) -> String {
    if existing.is_empty() {
        addition.to_string()
    } else if existing.ends_with("\n\n") {
        format!("{existing}{addition}")
    } else if existing.ends_with('\n') {
        format!("{existing}\n{addition}")
    } else {
        format!("{existing}\n\n{addition}")
    }
}

fn profile_host(profile: &Profile) -> &str {
    match &profile.spec {
        ProfileKind::Ssh { ssh } => &ssh.host,
        ProfileKind::Rdp { rdp } => &rdp.host,
        ProfileKind::Vnc { spec } => &spec.host,
    }
}

fn resolve_profile_links(
    catalog: &[Profile],
    requested_ids: &[String],
    requested_names: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut linked_ids = Vec::new();
    let mut linked_names = Vec::new();
    let mut seen = HashSet::new();

    for id in requested_ids {
        if let Some(p) = catalog.iter().find(|p| p.id.to_string() == *id) {
            let pid = p.id.to_string();
            if seen.insert(pid.clone()) {
                linked_ids.push(pid);
                linked_names.push(p.name.clone());
            }
        }
    }

    for needle in requested_names {
        let q = needle.trim().to_lowercase();
        if q.is_empty() {
            continue;
        }
        let exact: Vec<&Profile> = catalog
            .iter()
            .filter(|p| p.name.to_lowercase() == q || profile_host(p).to_lowercase() == q)
            .collect();
        let matches: Vec<&Profile> = if !exact.is_empty() {
            exact
        } else {
            let partial: Vec<&Profile> = catalog
                .iter()
                .filter(|p| {
                    p.name.to_lowercase().contains(&q)
                        || profile_host(p).to_lowercase().contains(&q)
                })
                .collect();
            if partial.len() == 1 {
                partial
            } else {
                Vec::new()
            }
        };
        for p in matches {
            let pid = p.id.to_string();
            if seen.insert(pid.clone()) {
                linked_ids.push(pid);
                linked_names.push(p.name.clone());
            }
        }
    }
    (linked_ids, linked_names)
}

async fn resolve_bound_terminal_profiles(
    state: &AppState,
    bindings: &[terminal::Binding],
    catalog: &[Profile],
) -> (Vec<String>, Vec<String>) {
    let channels = state.channels.lock().await;
    let mut ids = Vec::new();
    let mut hosts = Vec::new();
    for binding in bindings {
        let Ok(sid) = binding.id() else { continue };
        if let Some(SessionChannel::Ssh(entry)) = channels.get(&SessionId(sid)) {
            if let Some(pid) = entry.profile_id {
                ids.push(pid.to_string());
            } else if let Some(host) = &entry.host {
                hosts.push(host.clone());
            }
        }
    }
    drop(channels);
    resolve_profile_links(catalog, &ids, &hosts)
}

pub(super) async fn execute(
    state: &AppState,
    generation: &str,
    selected: &[SelectedNote],
    bindings: &[terminal::Binding],
    allow_any_saved: bool,
    call: &ToolCall,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    if cancel.is_cancelled() {
        return Err("Canceled".into());
    }
    let action = parse_action(selected, allow_any_saved, call)?;

    if let NoteAction::List { query } = action {
        let notes_store = state
            .get_or_open_notes()
            .await?
            .ok_or("Notes store is unavailable")?;
        let list = notes::dispatch(&notes_store, "notes.list", json!({}), &[])?;
        let q = query.as_deref().map(str::to_lowercase);
        let items: Vec<Value> = list["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|n| {
                if let Some(q) = &q {
                    let title = n["title"].as_str().unwrap_or("").to_lowercase();
                    title.contains(q)
                } else {
                    true
                }
            })
            .take(MAX_LIST_NOTES)
            .map(|n| {
                json!({
                    "id": n["id"],
                    "title": n["title"],
                    "tags": n["tags"],
                    "profileIds": n["profile_ids"],
                })
            })
            .collect();
        return Ok(json!({ "notes": items }));
    }

    // Every note write requires explicit one-use approval in the local UI.
    let allowed = state.ai.approval(generation, call, cancel).await?;
    if cancel.is_cancelled() {
        return Err("Canceled".into());
    }
    if !allowed {
        return Ok(json!({
            "denied": true,
            "message": "User refused this exact tool call; do not retry without new user direction."
        }));
    }

    let notes_store = state
        .get_or_open_notes()
        .await?
        .ok_or("Notes store is unavailable")?;
    let catalog: Vec<Profile> = match state.profiles.lock().await.clone() {
        Some(store) => store.list().await.map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let all_profile_ids: Vec<String> = catalog.iter().map(|p| p.id.to_string()).collect();

    match action {
        NoteAction::List { .. } => unreachable!(),
        NoteAction::Create {
            title,
            markdown,
            tags,
            profile_ids,
            profile_names,
            link_bound_terminal,
            parent_id,
        } => {
            let (mut linked_ids, mut linked_names) =
                resolve_profile_links(&catalog, &profile_ids, &profile_names);
            if link_bound_terminal {
                let (b_ids, b_names) =
                    resolve_bound_terminal_profiles(state, bindings, &catalog).await;
                for (id, name) in b_ids.into_iter().zip(b_names) {
                    if !linked_ids.contains(&id) {
                        linked_ids.push(id);
                        linked_names.push(name);
                    }
                }
            }
            let id = Uuid::new_v4().to_string();
            let bytes_written = markdown.len();
            let note = json!({
                "id": id,
                "parent_id": parent_id,
                "title": title,
                "markdown": markdown,
                "tags": tags,
                "profile_ids": linked_ids,
            });
            let saved = notes::dispatch(
                &notes_store,
                "notes.put",
                json!({ "note": note, "expectedVersion": 0 }),
                &all_profile_ids,
            )?;
            Ok(json!({
                "saved": true,
                "created": true,
                "noteId": saved["id"],
                "title": saved["title"],
                "version": saved["version"],
                "linkedProfiles": linked_names,
                "bytesWritten": bytes_written
            }))
        }
        NoteAction::Append { note_id, content } => {
            let list = notes::dispatch(&notes_store, "notes.list", json!({}), &[])?;
            let mut note = list["notes"]
                .as_array()
                .and_then(|arr| {
                    arr.iter()
                        .find(|n| n["id"].as_str() == Some(note_id.as_str()))
                })
                .cloned()
                .ok_or("Note not found")?;
            let expected_version = note["version"].as_u64().unwrap_or(0);
            let existing = note["markdown"].as_str().unwrap_or("");
            let combined = append_markdown(existing, &content);
            if combined.len() > MAX_MARKDOWN_BYTES {
                return Err("Updated note exceeds maximum size".into());
            }
            let bytes_written = combined.len();
            note["markdown"] = Value::String(combined);
            let saved = notes::dispatch(
                &notes_store,
                "notes.put",
                json!({ "note": note, "expectedVersion": expected_version }),
                &all_profile_ids,
            )?;
            Ok(json!({
                "saved": true,
                "noteId": saved["id"],
                "title": saved["title"],
                "version": saved["version"],
                "bytesWritten": bytes_written
            }))
        }
        NoteAction::Update {
            note_id,
            markdown,
            title,
            tags,
            profile_ids,
            profile_names,
            link_bound_terminal,
        } => {
            let list = notes::dispatch(&notes_store, "notes.list", json!({}), &[])?;
            let mut note = list["notes"]
                .as_array()
                .and_then(|arr| {
                    arr.iter()
                        .find(|n| n["id"].as_str() == Some(note_id.as_str()))
                })
                .cloned()
                .ok_or("Note not found")?;
            let expected_version = note["version"].as_u64().unwrap_or(0);
            if let Some(t) = title {
                note["title"] = Value::String(t);
            }
            if let Some(t) = tags {
                note["tags"] = json!(t);
            }
            let mut linked_names: Option<Vec<String>> = None;
            if profile_ids.is_some() || profile_names.is_some() || link_bound_terminal {
                let mut ids: Vec<String> = if profile_ids.is_some() || profile_names.is_some() {
                    let (resolved, _) = resolve_profile_links(
                        &catalog,
                        profile_ids.as_deref().unwrap_or(&[]),
                        profile_names.as_deref().unwrap_or(&[]),
                    );
                    resolved
                } else {
                    note["profile_ids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                };
                if link_bound_terminal {
                    let (b_ids, _) =
                        resolve_bound_terminal_profiles(state, bindings, &catalog).await;
                    for id in b_ids {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
                let names: Vec<String> = ids
                    .iter()
                    .filter_map(|id| {
                        catalog
                            .iter()
                            .find(|p| p.id.to_string() == *id)
                            .map(|p| p.name.clone())
                    })
                    .collect();
                note["profile_ids"] = json!(ids);
                linked_names = Some(names);
            }
            let bytes_written = if let Some(md) = markdown {
                let len = md.len();
                note["markdown"] = Value::String(md);
                len
            } else {
                note["markdown"].as_str().map_or(0, str::len)
            };
            let saved = notes::dispatch(
                &notes_store,
                "notes.put",
                json!({ "note": note, "expectedVersion": expected_version }),
                &all_profile_ids,
            )?;
            let mut out = json!({
                "saved": true,
                "noteId": saved["id"],
                "title": saved["title"],
                "version": saved["version"],
                "bytesWritten": bytes_written
            });
            if let Some(names) = linked_names {
                out["linkedProfiles"] = json!(names);
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_markdown_adds_clean_separator() {
        assert_eq!(append_markdown("", "hello"), "hello");
        assert_eq!(append_markdown("a", "b"), "a\n\nb");
        assert_eq!(append_markdown("a\n", "b"), "a\n\nb");
        assert_eq!(append_markdown("a\n\n", "b"), "a\n\nb");
    }

    #[test]
    fn resolve_note_id_restricts_when_unscoped_disabled() {
        let selected = vec![SelectedNote {
            id: "n1".into(),
            title: "Cert".into(),
        }];
        assert_eq!(resolve_note_id(&selected, &json!({}), false).unwrap(), "n1");
        assert_eq!(
            resolve_note_id(&selected, &json!({"noteId": "n1"}), false).unwrap(),
            "n1"
        );
        assert!(resolve_note_id(&selected, &json!({"noteId": "other"}), false).is_err());
        assert_eq!(
            resolve_note_id(&selected, &json!({"noteId": "other"}), true).unwrap(),
            "other"
        );
    }

    #[test]
    fn resolve_profile_links_matches_by_name_or_host() {
        let p: Profile = serde_json::from_value(json!({
            "id": Uuid::new_v4(),
            "name": "kmovh-freu",
            "kind": "ssh",
            "ssh": {
                "host": "10.10.0.5",
                "port": 22,
                "user": "root",
                "auth": "Agent"
            }
        }))
        .unwrap();
        let (ids, names) =
            resolve_profile_links(std::slice::from_ref(&p), &[], &["kmovh-freu".into()]);
        assert_eq!(ids, vec![p.id.to_string()]);
        assert_eq!(names, vec!["kmovh-freu"]);

        let (ids2, _) = resolve_profile_links(std::slice::from_ref(&p), &[], &["10.10.0.5".into()]);
        assert_eq!(ids2, vec![p.id.to_string()]);
    }
}
