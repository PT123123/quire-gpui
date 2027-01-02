//! Core-only session. UI previews and IME text do not enter this module.
use anyhow::{Context, Result, bail};
use quire_core::{
    core::{
        board::BoardCatalog,
        command::{self, Command},
        database::{
            DatabaseCatalog, DatabaseDraft, DatabaseId, PropertyId, RecordId, View, ViewId,
            ViewLayout,
        },
        document::{Document, Entry},
        history::History,
        organizer::{
            self, ListId, Note, NoteId, OrganizerCatalog, Priority, Repeat, Subtask, Task, TaskId,
            TaskList,
        },
        persistence::{Change, Repository},
        types::{
            Attachment, AttachmentId, Block, BlockId, BlockKind, ColorKind, Lang, Mark, MarkKind,
            ORGANIZER_STACK, OrderKey, Page, PageFont, PageId, PageKind,
        },
    },
    services::attachment_store::AttachmentStore,
    services::persistence::PersistenceService,
    storage::{SqliteRepository, backup::OpenReport},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;

/// How many rows the sync book keeps. The book is also the settings page's
/// device list, so a test rig or a reinstall-heavy week — every install mints
/// a new id — must not be able to grow it without bound: past the cap the
/// freshest rows stay and the rest leave. A dropped device re-enters through
/// its next announcement, so the cap costs nothing but stale paper.
pub const SYNC_PEER_BOOK_CAP: usize = 64;

/// The book's own hygiene, applied at the write path: one row per address
/// (`engine::one_address_one_row` — generations of one device collapse into
/// their newest row), then the cap. Rows without an address are hand-entered
/// and survive both steps untouched: an address is the dedupe key, and they
/// have none.
pub fn sync_compact_book(
    peers: Vec<quire_core::services::sync::engine::PeerRecord>,
) -> Vec<quire_core::services::sync::engine::PeerRecord> {
    let (hand_entered, addressed): (Vec<_>, Vec<_>) =
        peers.into_iter().partition(|peer| peer.ip.is_empty());
    let mut compacted = quire_core::services::sync::engine::one_address_one_row(addressed);
    compacted.extend(hand_entered);
    if compacted.len() > SYNC_PEER_BOOK_CAP {
        compacted.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        compacted.truncate(SYNC_PEER_BOOK_CAP);
    }
    compacted
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingOrganizerDelete {
    pub token: u64,
    pub ids: Vec<u64>,
    pub is_task: bool,
    pub message: String,
}

/// How much a library holds, used on both sides of [`Session::import_library`].
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    pages: usize,
    blocks: usize,
    notes: usize,
    tasks: usize,
    attachments: usize,
}

impl Counts {
    fn of(session: &Session) -> Self {
        Self {
            pages: session.pages.iter().filter(|page| !page.template).count(),
            blocks: session.document.all_blocks().count(),
            notes: session.organizer.live_notes().count(),
            tasks: session.organizer.live_tasks().count(),
            attachments: session.attachments.len(),
        }
    }
}

/// What one [`Session::import_library`] call changed, printed by
/// `--import-library` and asserted by its gates.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub source: PathBuf,
    pub pages_before: usize,
    pub pages_after: usize,
    pub blocks_before: usize,
    pub blocks_after: usize,
    pub notes_before: usize,
    pub notes_after: usize,
    pub tasks_before: usize,
    pub tasks_after: usize,
    pub attachments_before: usize,
    pub attachments_after: usize,
    /// Titles of the pages whose ids this library did not have before.
    pub imported_pages: Vec<String>,
}

pub struct Session {
    pub path: PathBuf,
    pub startup_notice: Option<String>,
    pub startup_area: String,
    pub pages: Vec<Page>,
    settings: BTreeMap<String, String>,
    pub page: Page,
    pub document: Document,
    pub persistence: Arc<PersistenceService>,
    pub repo: Arc<SqliteRepository>,
    pub attachments: BTreeMap<u64, Attachment>,
    pub organizer: OrganizerCatalog,
    /// Shared page boards, loaded whole like the organizer. The shells mutate
    /// them only through the core catalog so the change stream and the sync
    /// revisions describe the same event.
    pub boards: BoardCatalog,
    pub databases: DatabaseCatalog,
    attachment_store: AttachmentStore,
    next_attachment_id: u64,
    history: History,
    organizer_batch: Option<Entry>,
    page_versions: BTreeMap<u64, Vec<(i64, String)>>,
    typing: Option<(BlockId, Entry, Instant)>,
    pending_organizer_delete: Option<PendingOrganizerDelete>,
    next_organizer_delete_token: u64,
    // LAN sync's real-time clock: unix seconds of the last content write (the
    // write-kick's stamp), the suppress flag `sync_apply_remote` holds so a
    // merge never reads as a fresh local edit, and the per-peer cooldown that
    // keeps a dead or frozen peer from being hammered by every burst.
    sync_retry_after: HashMap<String, u64>,
    // Prevent two GPUI instances allocating IDs against the same stale document.
    _instance_lock: std::fs::File,
}

/// One library, one writer at a time (docs/07:「同库不允许两版并发写入」).
///
/// Both desktops load the whole library into memory and flush their own change
/// lists, so a second writer does not merge with the first — it silently
/// overwrites it later. `<db>.gpui.lock` only speaks for GPUI, and the legacy
/// desktop answers to no lock file of ours. SQLite keeps `<db>-shm` open for as
/// long as a connection is attached to the WAL, so asking for that file
/// *exclusively* (share mode 0) detects an attached foreign connection without
/// needing the other program's cooperation. A `-shm` nobody holds is left over
/// from an unclean exit, the exclusive open succeeds, and the library still
/// opens — this check can never strand a library on its own.
fn ensure_no_other_quire_holds_it(path: &Path) -> Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let mut shm = path.as_os_str().to_os_string();
    shm.push("-shm");
    let shm = PathBuf::from(shm);
    if !shm.is_file() {
        return Ok(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    match options.open(&shm) {
        Ok(_exclusive) => Ok(()),
        Err(error) => bail!(
            "旧版 Quire 桌面端正打开着这个库：{}（{error}）\n两个版本不能同时写一套数据，先退出另一个再打开。",
            path.display()
        ),
    }
}

fn snap_left(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    text.grapheme_indices(true)
        .take_while(|(start, _)| *start <= byte)
        .last()
        .map_or(0, |(start, _)| start)
}

fn board_now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn converted_note_task_title(note: &Note) -> String {
    if note.title.trim().is_empty() {
        note.body
            .lines()
            .map(|line| {
                line.trim()
                    .trim_start_matches(['#', '>', '-', '*', '+'])
                    .trim()
            })
            .find(|line| !line.is_empty())
            .unwrap_or("新任务")
            .chars()
            .take(50)
            .collect()
    } else {
        note.title.trim().chars().take(50).collect()
    }
}

fn resolve_organizer_note(
    catalog: &OrganizerCatalog,
    op: &serde_json::Value,
) -> std::result::Result<NoteId, String> {
    if let Some(name) = op.get("uuid").and_then(serde_json::Value::as_str) {
        if let Some(id) = name
            .strip_prefix("local:")
            .and_then(|raw| raw.parse::<u64>().ok())
        {
            if catalog.note(NoteId(id)).is_some() {
                return Ok(NoteId(id));
            }
        }
        if let Some(note) = catalog.notes.iter().find(|note| note.uuid == name) {
            return Ok(note.id);
        }
    }
    if let Some(id) = op.get("id").and_then(serde_json::Value::as_u64) {
        if catalog.note(NoteId(id)).is_some() {
            return Ok(NoteId(id));
        }
    }
    Err("需要提供 id 或 uuid 定位笔记".to_owned())
}

fn resolve_organizer_task(
    catalog: &OrganizerCatalog,
    op: &serde_json::Value,
) -> std::result::Result<TaskId, String> {
    if let Some(name) = op.get("uuid").and_then(serde_json::Value::as_str) {
        if let Some(id) = name
            .strip_prefix("local:")
            .and_then(|raw| raw.parse::<u64>().ok())
        {
            if catalog.task(TaskId(id)).is_some() {
                return Ok(TaskId(id));
            }
        }
        if let Some(task) = catalog.tasks.iter().find(|task| task.uuid == name) {
            return Ok(task.id);
        }
    }
    if let Some(id) = op.get("id").and_then(serde_json::Value::as_u64) {
        if catalog.task(TaskId(id)).is_some() {
            return Ok(TaskId(id));
        }
    }
    Err("需要提供 id 或 uuid 定位任务".to_owned())
}

fn split_marks(marks: &[Mark], at: usize) -> (Vec<Mark>, Vec<Mark>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    for mark in marks {
        if mark.start < at {
            let mut part = mark.clone();
            part.end = part.end.min(at);
            if part.start < part.end {
                left.push(part);
            }
        }
        if mark.end > at {
            let mut part = mark.clone();
            part.start = part.start.saturating_sub(at);
            part.end -= at;
            if part.start < part.end {
                right.push(part);
            }
        }
    }
    (left, right)
}

fn adjust_marks(old: &str, new: &str, marks: &[Mark]) -> Vec<Mark> {
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let old_rest = &old[prefix..];
    let new_rest = &new[prefix..];
    let suffix = old_rest
        .chars()
        .rev()
        .zip(new_rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    let mut adjusted = Vec::new();
    for mark in marks {
        if mark.end <= prefix {
            adjusted.push(mark.clone());
        } else if mark.start >= old_end {
            let mut shifted = mark.clone();
            shifted.start = new_end + (mark.start - old_end);
            shifted.end = new_end + (mark.end - old_end);
            adjusted.push(shifted);
        } else {
            if mark.start < prefix {
                let mut left = mark.clone();
                left.end = prefix;
                if left.start < left.end {
                    adjusted.push(left);
                }
            }
            if mark.end > old_end {
                let mut right = mark.clone();
                right.start = new_end;
                right.end = new_end + (mark.end - old_end);
                if right.start < right.end {
                    adjusted.push(right);
                }
            }
        }
    }
    adjusted
}
/// Map inline marks through one replaced byte range: marks wholly before it
/// stay, marks wholly after it shift, and a mark crossing either edge is split
/// so the visible left and right pieces keep their styling. `offset` shifts
/// every result, which is how marks from the tail block follow the merged
/// prefix.
fn marks_through_replacement(
    marks: &[Mark],
    cut: Range<usize>,
    insert_len: usize,
    offset: usize,
) -> Vec<Mark> {
    let mut adjusted = Vec::new();
    for mark in marks {
        if mark.end <= cut.start {
            let mut keep = mark.clone();
            keep.start += offset;
            keep.end += offset;
            adjusted.push(keep);
        } else if mark.start >= cut.end {
            let mut keep = mark.clone();
            keep.start = offset + cut.start + insert_len + (mark.start - cut.end);
            keep.end = offset + cut.start + insert_len + (mark.end - cut.end);
            adjusted.push(keep);
        } else {
            if mark.start < cut.start {
                let mut left = mark.clone();
                left.start += offset;
                left.end = offset + cut.start;
                if left.start < left.end {
                    adjusted.push(left);
                }
            }
            if mark.end > cut.end {
                let mut right = mark.clone();
                right.start = offset + cut.start + insert_len;
                right.end = offset + cut.start + insert_len + (mark.end - cut.end);
                if right.start < right.end {
                    adjusted.push(right);
                }
            }
        }
    }
    adjusted
}

fn normalize_page_tree(pages: &mut [quire_core::services::sync::model::SPage]) {
    let original = pages.to_vec();
    for page in pages {
        let mut parent = page.parent;
        let mut seen = std::collections::HashSet::new();
        seen.insert(page.id);
        let mut valid = true;
        while let Some(id) = parent {
            if !seen.insert(id) {
                valid = false;
                break;
            }
            parent = original
                .iter()
                .find(|candidate| candidate.id == id)
                .and_then(|candidate| candidate.parent);
            if !original.iter().any(|candidate| candidate.id == id) {
                valid = false;
                break;
            }
        }
        if !valid {
            page.parent = None;
        }
    }
}
fn normalize_block_tree(blocks: &mut [quire_core::services::sync::model::SBlock]) {
    let original = blocks.to_vec();
    for block in blocks {
        let mut parent = block.parent;
        let mut seen = std::collections::HashSet::new();
        seen.insert(block.id);
        let mut valid = true;
        while let Some(id) = parent {
            if !seen.insert(id) {
                valid = false;
                break;
            }
            parent = original
                .iter()
                .find(|candidate| candidate.id == id)
                .and_then(|candidate| candidate.parent);
            if !original.iter().any(|candidate| candidate.id == id) {
                valid = false;
                break;
            }
        }
        if !valid {
            block.parent = None;
        }
    }
}

fn sync_database_changes(
    local: &[quire_core::services::sync::model::SDatabase],
    merged: &[quire_core::services::sync::model::SDatabase],
    changes: &mut Vec<quire_core::core::persistence::Change>,
) {
    use quire_core::core::{
        database::{CellValue, DatabaseId, PropertyId, RecordId, ViewId},
        persistence::Change,
    };
    for db in merged {
        let db_id = DatabaseId(db.id);
        let Some(before_db) = local.iter().find(|row| row.id == db.id) else {
            changes.push(Change::DatabaseCreated(db.to_core_entity()));
            changes.extend(
                db.properties
                    .iter()
                    .map(|property| Change::PropertyAdded(property.to_core())),
            );
            changes.extend(
                db.views
                    .iter()
                    .map(|view| Change::ViewAdded(view.to_core())),
            );
            continue;
        };
        if before_db.name != db.name {
            changes.push(Change::DatabaseRenamed {
                id: db_id,
                name: db.name.clone(),
            });
        }
        if before_db.template != db.template {
            changes.push(Change::DatabaseTemplateSet {
                id: db_id,
                template: db.template.clone(),
            });
        }
        for property in &db.properties {
            match before_db
                .properties
                .iter()
                .find(|row| row.id == property.id)
            {
                None => changes.push(Change::PropertyAdded(property.to_core())),
                Some(before) => {
                    let id = PropertyId(property.id);
                    if before.name != property.name {
                        changes.push(Change::PropertyRenamed {
                            id,
                            name: property.name.clone(),
                        });
                    }
                    if before.kind != property.kind {
                        changes.push(Change::PropertyKindSet {
                            id,
                            kind: property.to_core().kind,
                        });
                    }
                    if before.config != property.config {
                        changes.push(Change::PropertyConfigSet {
                            id,
                            config: property.config.clone(),
                        });
                    }
                    if before.ord != property.ord {
                        changes.push(Change::PropertyOrdSet {
                            id,
                            ord: quire_core::core::OrderKey(property.ord),
                        });
                    }
                }
            }
        }
        for view in &db.views {
            match before_db.views.iter().find(|row| row.id == view.id) {
                None => changes.push(Change::ViewAdded(view.to_core())),
                Some(before) => {
                    let id = ViewId(view.id);
                    if before.name != view.name {
                        changes.push(Change::ViewRenamed {
                            id,
                            name: view.name.clone(),
                        });
                    }
                    if before.layout != view.layout {
                        changes.push(Change::ViewLayoutSet {
                            id,
                            layout: view.to_core().layout,
                        });
                    }
                    if before.definition != view.definition {
                        changes.push(Change::ViewDefinitionSet {
                            id,
                            definition: view.definition.clone(),
                        });
                    }
                    if before.ord != view.ord {
                        changes.push(Change::ViewOrdSet {
                            id,
                            ord: quire_core::core::OrderKey(view.ord),
                        });
                    }
                }
            }
        }
    }
    let local_records: Vec<_> = local.iter().flat_map(|db| db.records.iter()).collect();
    let local_values: std::collections::HashMap<_, _> = local
        .iter()
        .flat_map(|db| {
            db.values
                .iter()
                .map(|value| ((value.record, value.property), value))
        })
        .collect();
    let merged_record_ids: std::collections::HashSet<_> = merged
        .iter()
        .flat_map(|db| db.records.iter().map(|row| row.id))
        .collect();
    let merged_value_ids: std::collections::HashSet<_> = merged
        .iter()
        .flat_map(|db| db.values.iter().map(|value| (value.record, value.property)))
        .collect();
    for db in merged {
        for record in &db.records {
            let id = RecordId(record.id);
            match local_records.iter().find(|row| row.id == record.id) {
                None => changes.push(Change::RecordCreated(record.to_core_record())),
                Some(before) => {
                    if before.ord != record.ord {
                        changes.push(Change::RecordOrdSet {
                            id,
                            ord: quire_core::core::OrderKey(record.ord),
                        });
                    }
                    if before.page != record.page {
                        changes.push(Change::RecordPageSet {
                            id,
                            page: record.page.map(quire_core::core::types::PageId),
                        });
                    }
                }
            }
        }
        for value in &db.values {
            if local_values
                .get(&(value.record, value.property))
                .is_none_or(|before| *before != value)
            {
                changes.push(Change::CellSet {
                    record: RecordId(value.record),
                    property: PropertyId(value.property),
                    value: value.to_core(),
                });
            }
        }
    }
    for (key, _) in &local_values {
        if !merged_value_ids.contains(key) {
            changes.push(Change::CellSet {
                record: RecordId(key.0),
                property: PropertyId(key.1),
                value: CellValue::Empty,
            });
        }
    }
    for record in &local_records {
        if !merged_record_ids.contains(&record.id) {
            changes.push(Change::RecordDeleted {
                id: RecordId(record.id),
            });
        }
    }
    for db in local {
        for property in &db.properties {
            if !merged.iter().any(|row| {
                row.properties
                    .iter()
                    .any(|candidate| candidate.id == property.id)
            }) {
                changes.push(Change::PropertyDeleted {
                    id: PropertyId(property.id),
                });
            }
        }
        for view in &db.views {
            if !merged
                .iter()
                .any(|row| row.views.iter().any(|candidate| candidate.id == view.id))
            {
                changes.push(Change::ViewDeleted {
                    id: ViewId(view.id),
                });
            }
        }
    }
    let merged_db_ids: std::collections::HashSet<_> = merged.iter().map(|db| db.id).collect();
    for db in local {
        if !merged_db_ids.contains(&db.id) {
            changes.push(Change::DatabaseDeleted {
                id: DatabaseId(db.id),
            });
        }
    }
}

fn sync_organizer_changes(
    local: &quire_core::services::sync::model::SyncSnapshot,
    merged: &quire_core::services::sync::model::SyncSnapshot,
    changes: &mut Vec<quire_core::core::persistence::Change>,
) {
    use quire_core::core::{
        organizer::{ListId, NoteId, TaskId},
        persistence::Change,
    };
    for note in &merged.notes {
        let row = note.to_core();
        match local.notes.iter().find(|before| before.id == note.id) {
            None => changes.push(Change::NoteAdded(row)),
            Some(before) if before != note => changes.push(Change::NoteUpdated(row)),
            _ => {}
        }
    }
    let notes: std::collections::HashSet<_> = merged.notes.iter().map(|row| row.id).collect();
    for note in &local.notes {
        if !notes.contains(&note.id) {
            changes.push(Change::NoteDeleted {
                id: NoteId(note.id),
            });
        }
    }
    for list in &merged.lists {
        let row = list.to_core();
        match local.lists.iter().find(|before| before.id == list.id) {
            None => changes.push(Change::TaskListAdded(row)),
            Some(before) if before != list => changes.push(Change::TaskListUpdated(row)),
            _ => {}
        }
    }
    for task in &merged.tasks {
        let row = task.to_core();
        match local.tasks.iter().find(|before| before.id == task.id) {
            None => changes.push(Change::TaskAdded(row)),
            Some(before) if before != task => changes.push(Change::TaskUpdated(row)),
            _ => {}
        }
    }
    let tasks: std::collections::HashSet<_> = merged.tasks.iter().map(|row| row.id).collect();
    for task in &local.tasks {
        if !tasks.contains(&task.id) {
            changes.push(Change::TaskDeleted {
                id: TaskId(task.id),
            });
        }
    }
    let lists: std::collections::HashSet<_> = merged.lists.iter().map(|row| row.id).collect();
    for list in &local.lists {
        if !lists.contains(&list.id) {
            changes.push(Change::TaskListDeleted {
                id: ListId(list.id),
            });
        }
    }
}

impl Session {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_snapshot_interval(path, None)
    }

    fn open_with_snapshot_interval(path: &Path, snapshot_interval_ms: Option<i64>) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".gpui.lock");
        let instance_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        instance_lock
            .try_lock()
            .context("此库已被另一个 Quire GPUI 实例打开")?;
        // Past this point no other GPUI can be in the library, so anything the
        // probe below finds is the legacy desktop.
        ensure_no_other_quire_holds_it(path)?;
        let (repo, open_report) = SqliteRepository::open_with_report(path)
            .context("无法打开库；不会覆盖或重建已有文件")?;
        let repo = Arc::new(repo);
        let loaded = repo.load()?;
        let startup_area = loaded
            .meta
            .get("current-area")
            .cloned()
            .unwrap_or_else(|| "docs".to_owned());
        let restored_current = loaded
            .meta
            .get("current-page")
            .and_then(|id| id.parse::<u64>().ok())
            .map(PageId);
        let mut page_versions: BTreeMap<u64, Vec<(i64, String)>> = BTreeMap::new();
        for (page, created, label) in loaded.meta.iter().filter_map(|(key, label)| {
            quire_core::storage::versions::parse_key(key)
                .map(|(page, created)| (page, created, label.clone()))
        }) {
            if page > 0 && created > 0 {
                page_versions
                    .entry(page as u64)
                    .or_default()
                    .push((created, label));
            }
        }
        for versions in page_versions.values_mut() {
            versions.sort_by(|a, b| b.0.cmp(&a.0));
        }
        let organizer = repo.load_organizer()?;
        let databases = repo.load_databases()?;
        let attachments = repo
            .load_attachments()?
            .into_iter()
            .map(|attachment| (attachment.id.as_u64(), attachment))
            .collect::<BTreeMap<_, _>>();
        let next_attachment_id = attachments
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(1);
        let attachment_store = AttachmentStore::for_db(Some(path));
        let boards = BoardCatalog::from_persisted(loaded.boards.clone());
        let mut pages = loaded.pages.clone();
        pages.sort_by_key(|p| p.order);
        let selected = restored_current
            .and_then(|id| pages.iter().find(|page| page.id == id && !page.template))
            .or_else(|| pages.iter().find(|p| !p.template && p.parent.is_none()))
            .cloned()
            .or_else(|| pages.iter().find(|p| !p.template).cloned());
        let create_initial_page = selected.is_none();
        let page = selected.unwrap_or(Page {
            kind: Default::default(),
            id: PageId(pages.iter().map(|page| page.id.0).max().unwrap_or(0) + 1),
            title: "未命名".into(),
            parent: None,
            order: OrderKey(1 << 32),
            favorite: false,
            expanded: true,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        });
        if create_initial_page {
            // The synthetic first page is persisted below; it also belongs in
            // the live workspace tree so later imports and page creation do
            // not reuse its id or leave it out of navigation.
            pages.push(page.clone());
        }
        let mut document = Document::new(1);
        for p in &pages {
            document.set_page_blocks(
                p.id,
                loaded
                    .blocks
                    .iter()
                    .filter(|b| b.page == p.id)
                    .cloned()
                    .collect(),
            );
        }
        let persistence = if let Some(interval_ms) = snapshot_interval_ms {
            let snapshot_repo = repo.clone();
            Arc::new(
                PersistenceService::with_default_clock(repo.clone())
                    .with_snapshotter(interval_ms, move || snapshot_repo.snapshot()),
            )
        } else {
            Arc::new(
                PersistenceService::with_default_clock(repo.clone()).with_database_snapshots(&repo),
            )
        };
        if create_initial_page {
            persistence.record(vec![Change::PageCreated(page.clone())]);
        }
        let mut session = Self {
            path: path.into(),
            startup_notice: open_report_notice(&open_report, repo.path().unwrap_or(path)),
            startup_area,
            pages,
            settings: loaded.settings,
            page,
            document,
            persistence,
            repo,
            attachments,
            organizer,
            boards,
            databases,
            attachment_store,
            next_attachment_id,
            history: History::default(),
            organizer_batch: None,
            page_versions,
            typing: None,
            pending_organizer_delete: None,
            next_organizer_delete_token: 0,
            sync_retry_after: HashMap::new(),
            _instance_lock: instance_lock,
        };
        if session.blocks().is_empty() && !session.page.locked {
            let command = Command::AppendBlock {
                kind: BlockKind::Paragraph,
                text: String::new(),
            };
            if let Some(entry) = command::plan(&mut session.document, session.page.id, command) {
                session.document.apply(&entry.apply);
                session.persistence.record(entry.apply);
            }
        }
        session.seed_builtin_templates();
        // The first open after the subpage-row fix repairs the hierarchy a
        // pre-fix library has: children that only exist in the tree get the
        // body row Notion would have drawn. The marker inside makes it once.
        session.backfill_page_body_blocks();
        let board_device = session.sync_self_info().id;
        session.boards.set_device(&board_device);
        // Startup runs before the event loop, not in render or a keystroke handler.
        session.persistence.force_flush()?;
        Ok(session)
    }

    fn seed_builtin_templates(&mut self) {
        const SEEDED_KEY: &str = "gpui.templates-seeded-v1";
        if self.setting(SEEDED_KEY) == Some("true") {
            return;
        }
        let mut next_page = self
            .pages
            .iter()
            .map(|page| page.id.0)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut next_order = self
            .pages
            .iter()
            .filter(|page| page.template)
            .map(|page| page.order)
            .max();
        let mut changes = Vec::new();
        for preset in quire_core::core::template::PRESETS {
            // Per preset, not per library: the Slint desktop seeds this same
            // list under its own settings key, so the first GPUI open of a
            // library it already prepared would otherwise add a second copy of
            // every template beside the pages the user has.
            if self
                .pages
                .iter()
                .any(|page| page.template && page.title == preset.name)
            {
                continue;
            }
            let order = OrderKey::between(next_order, None).unwrap_or(OrderKey::FIRST);
            next_order = Some(order);
            let page = Page {
                kind: Default::default(),
                id: PageId(next_page),
                title: preset.name.into(),
                parent: None,
                order,
                favorite: false,
                expanded: false,
                font: PageFont::Default,
                full_width: false,
                small_text: false,
                icon: String::new(),
                cover: None,
                locked: false,
                template: true,
            };
            next_page = next_page.saturating_add(1);
            let imported = {
                let mut allocate = || self.document.alloc_block_id();
                quire_core::services::import_service::import_markdown(
                    preset.markdown,
                    &page,
                    &mut allocate,
                )
            };
            self.document.apply(&imported);
            changes.extend(imported);
            self.pages.push(page);
        }
        self.pages.sort_by_key(|page| (page.parent, page.order));
        self.settings.insert(SEEDED_KEY.into(), "true".into());
        changes.push(Change::SettingSet {
            key: SEEDED_KEY.into(),
            value: "true".into(),
        });
        self.persistence.record(changes);
    }
    pub fn blocks(&self) -> &[Block] {
        self.document.page_blocks(self.page.id)
    }

    /// Remove attachment records and files that cannot be reached from the
    /// current document, page covers, undo/redo history, named versions, or
    /// the editor's internal copied-block buffer.
    pub fn reclaim_attachments(&mut self, clipboard: Option<&[Block]>) -> Result<String> {
        if self.repo.path().is_none() {
            return Ok("运行于内存模式 — 无需清理".into());
        }

        // Flush before scanning so an earlier queued AttachmentAdded cannot
        // recreate a row after its files have been removed.
        self.persistence.force_flush()?;

        let mut live: BTreeSet<i64> = self
            .document
            .all_blocks()
            .filter_map(|block| block.attachment)
            .map(|id| id.as_u64() as i64)
            .collect();
        live.extend(self.history.referenced_attachments());
        live.extend(
            self.pages
                .iter()
                .filter_map(|page| page.cover)
                .map(|id| id.as_u64() as i64),
        );
        if let Some(blocks) = clipboard {
            live.extend(
                blocks
                    .iter()
                    .filter_map(|block| block.attachment)
                    .map(|id| id.as_u64() as i64),
            );
        }

        // Version databases live outside the main attachment table, so their
        // attachment references are mirrored in metadata.
        let persisted = self.repo.load()?;
        for (key, value) in &persisted.meta {
            if key.starts_with(quire_core::storage::versions::KEY_FILES) {
                live.extend(quire_core::storage::versions::parse_ids(value));
            }
        }

        let doomed: Vec<Attachment> = self
            .attachments
            .values()
            .filter(|attachment| !live.contains(&(attachment.id.as_u64() as i64)))
            .cloned()
            .collect();
        if doomed.is_empty() {
            return Ok("没有可移除的未使用附件".into());
        }

        let changes: Vec<Change> = doomed
            .iter()
            .map(|attachment| Change::AttachmentDeleted { id: attachment.id })
            .collect();
        self.repo.apply(&changes)?;

        let mut freed = 0i64;
        let mut stuck = Vec::new();
        for attachment in &doomed {
            stuck.extend(self.attachment_store.remove(attachment));
            self.attachments.remove(&attachment.id.as_u64());
            freed += attachment.bytes.max(0);
        }

        let mut notice = format!(
            "已移除 {} 个未使用的附件（{}）",
            doomed.len(),
            quire_core::services::attachment_store::format_size(freed),
        );
        if !stuck.is_empty() {
            notice.push_str(&format!("，但有 {} 个文件无法删除", stuck.len()));
        }
        Ok(notice)
    }

    pub fn page_versions(&self, page: PageId) -> &[(i64, String)] {
        self.page_versions
            .get(&page.0)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
    pub fn save_page_version(&mut self, page: PageId, label: &str) -> anyhow::Result<String> {
        anyhow::ensure!(
            self.pages
                .iter()
                .any(|candidate| candidate.id == page && !candidate.template),
            "找不到页面"
        );
        self.persistence.force_flush()?;
        let clean_label = label
            .trim()
            .chars()
            .filter(|ch| *ch != '\n' && *ch != '\r')
            .take(60)
            .collect::<String>();
        let mut created = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        let mut pinned = None;
        for _ in 0..5 {
            match quire_core::storage::versions::save(&self.repo, page.0 as i64, created)? {
                Some(ids) => {
                    pinned = Some(ids);
                    break;
                }
                None => created += 1,
            }
        }
        let pinned = pinned.ok_or_else(|| anyhow::anyhow!("这一秒已经保存过多个版本"))?;
        let mut versions = self.page_versions.get(&page.0).cloned().unwrap_or_default();
        let name = if clean_label.is_empty() {
            format!("版本 {}", versions.len() + 1)
        } else {
            clean_label
        };
        versions.push((created, name.clone()));
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        let mut changes = vec![
            Change::MetaSet {
                key: quire_core::storage::versions::label_key(page.0 as i64, created),
                value: name.clone(),
            },
            Change::MetaSet {
                key: quire_core::storage::versions::files_key(page.0 as i64, created),
                value: pinned
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            },
        ];
        while versions.len() > quire_core::storage::versions::MAX_PER_PAGE {
            let (old, _) = versions.pop().expect("length checked");
            quire_core::storage::versions::remove(&self.path, page.0 as i64, old)?;
            changes.push(Change::MetaDelete {
                key: quire_core::storage::versions::label_key(page.0 as i64, old),
            });
            changes.push(Change::MetaDelete {
                key: quire_core::storage::versions::files_key(page.0 as i64, old),
            });
        }
        self.page_versions.insert(page.0, versions);
        self.persistence.record(changes);
        self.persistence.force_flush()?;
        Ok(name)
    }
    pub fn version_diff(
        &self,
        page: PageId,
        created: i64,
    ) -> anyhow::Result<Vec<quire_core::core::diff::DiffLine>> {
        anyhow::ensure!(
            self.page_versions(page)
                .iter()
                .any(|(at, _)| *at == created),
            "找不到该版本"
        );
        let (_saved_page, blocks) =
            quire_core::storage::versions::read(&self.path, page.0 as i64, created)?;
        Ok(quire_core::core::diff::compare(
            &blocks,
            self.document.page_blocks(page),
        ))
    }
    pub fn restore_page_version(&mut self, page: PageId, created: i64) -> anyhow::Result<usize> {
        anyhow::ensure!(page == self.page.id, "请先打开该页面，再恢复它的版本");
        anyhow::ensure!(!self.page.locked, "此页面已锁定");
        anyhow::ensure!(
            self.page_versions(page)
                .iter()
                .any(|(at, _)| *at == created),
            "找不到该版本"
        );
        let (_saved_page, blocks) =
            quire_core::storage::versions::read(&self.path, page.0 as i64, created)?;
        let count = blocks.len();
        let roots = self
            .document
            .page_blocks(page)
            .iter()
            .filter(|block| block.parent.is_none())
            .map(|block| Command::DeleteBlock { id: block.id })
            .collect::<Vec<_>>();
        let mut commands = vec![Command::InsertForest {
            anchor: None,
            blocks,
        }];
        commands.extend(roots);
        let changes = command::exec_all(&mut self.document, &mut self.history, page, commands)
            .ok_or_else(|| anyhow::anyhow!("没有可恢复的内容"))?;
        self.persistence.record(changes);
        Ok(count)
    }
    pub fn delete_page_version(&mut self, page: PageId, created: i64) -> anyhow::Result<String> {
        let versions = self
            .page_versions
            .get_mut(&page.0)
            .ok_or_else(|| anyhow::anyhow!("找不到该版本"))?;
        let index = versions
            .iter()
            .position(|(at, _)| *at == created)
            .ok_or_else(|| anyhow::anyhow!("找不到该版本"))?;
        let (_, label) = versions.remove(index);
        quire_core::storage::versions::remove(&self.path, page.0 as i64, created)?;
        self.persistence.record(vec![
            Change::MetaDelete {
                key: quire_core::storage::versions::label_key(page.0 as i64, created),
            },
            Change::MetaDelete {
                key: quire_core::storage::versions::files_key(page.0 as i64, created),
            },
        ]);
        self.persistence.force_flush()?;
        Ok(label)
    }
    pub fn can_move_block_to(&self, id: BlockId, index: usize) -> bool {
        !self.page.locked
            && i32::try_from(index).is_ok_and(|index| {
                command::can_move_block_to(&self.document, self.page.id, id, index)
            })
    }
    pub fn make_database(&mut self, block: BlockId, name: String) -> Option<DatabaseId> {
        if self.page.locked {
            return None;
        }
        let db = DatabaseId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Databases)
                .ok()?
                .saturating_add(1),
        );
        let property = PropertyId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Properties)
                .ok()?
                .saturating_add(1),
        );
        let view = ViewId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Views)
                .ok()?
                .saturating_add(1),
        );
        let draft = DatabaseDraft::new(db, property, view, name);
        let database = draft.database.clone();
        let title = draft.title.clone();
        let first_view = draft.view.clone();
        let entry = command::plan(
            &mut self.document,
            self.page.id,
            Command::MakeDatabase { id: block, draft },
        )?;
        self.apply_entry(entry);
        self.databases.databases.push(database);
        self.databases.properties.push(title);
        self.databases.views.push(first_view);
        let _ = self.persistence.force_flush();
        Some(db)
    }
    pub fn link_database(&mut self, block: BlockId, database: DatabaseId) -> bool {
        if self.page.locked || self.databases.database(database).is_none() {
            return false;
        }
        self.end_typing();
        let Some(changes) = command::exec_all(
            &mut self.document,
            &mut self.history,
            self.page.id,
            vec![
                Command::ReplaceText {
                    id: block,
                    text: String::new(),
                },
                Command::LinkDatabase {
                    id: block,
                    db: database,
                },
            ],
        ) else {
            return false;
        };
        self.persistence.record(changes);
        true
    }
    pub fn add_database_record(
        &mut self,
        block: BlockId,
    ) -> Option<quire_core::core::database::RecordId> {
        if self.page.locked {
            return None;
        }
        let db = self.document.block(block)?.db_ref?;
        let id = quire_core::core::database::RecordId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Records)
                .ok()?
                .saturating_add(1),
        );
        let last = self.repo.last_record_ord(db).ok().flatten();
        let ord = OrderKey::between(last, None)?;
        let entry = command::plan(
            &mut self.document,
            self.page.id,
            Command::AddDatabaseRecord {
                block,
                record: id,
                ord,
            },
        )?;
        self.apply_entry(entry);
        let _ = self.persistence.force_flush();
        Some(id)
    }

    /// Save a record's stored cells as the defaults for future records in its
    /// database. The core template codec preserves typed values and skips
    /// absent cells, so templates use the same storage semantics as form input.
    pub fn save_database_record_as_template(
        &mut self,
        block: BlockId,
        record_id: RecordId,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(database) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(record) = self.repo.record(record_id)? else {
            return Ok(false);
        };
        if record.db != database {
            return Ok(false);
        }
        let property_ids = self
            .databases
            .properties_of(database)
            .map(|property| property.id)
            .collect::<BTreeSet<_>>();
        let cells = self
            .repo
            .record_values(record_id)?
            .into_iter()
            .filter(|(property, _)| property_ids.contains(property))
            .map(|(property, value)| (property.0, value))
            .collect::<Vec<_>>();
        let template = quire_core::core::database_template::from_cells(&cells);
        let database_row = self
            .databases
            .databases
            .iter()
            .find(|row| row.id == database)
            .context("数据库定义已不存在")?;
        if database_row.template == template {
            return Ok(false);
        }
        let from = database_row.template.clone();
        self.end_typing();
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseTemplate {
                block,
                db: database,
                from,
                to: template.clone(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.databases
            .databases
            .iter_mut()
            .find(|row| row.id == database)
            .expect("database validated above")
            .template = template;
        self.persistence.force_flush()?;
        Ok(true)
    }

    /// Open a database record as its corresponding page. Bare rows receive a
    /// child page on first open, and the record-to-page link is persisted in
    /// the same change batch as the page itself.
    pub fn open_database_record(
        &mut self,
        block: BlockId,
        record_id: RecordId,
    ) -> Result<Option<PageId>> {
        self.persistence.force_flush()?;
        let Some(database) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(None);
        };
        let Some(record) = self.repo.record(record_id)? else {
            return Ok(None);
        };
        if record.db != database {
            return Ok(None);
        }
        if let Some(page) = record.page {
            return Ok(Some(page));
        }

        let title = self
            .databases
            .title_property(database)
            .and_then(|property| self.repo.cell(record_id, property.id).ok())
            .map(|value| value.display())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "无标题".to_owned());
        let parent = self
            .document
            .block(block)
            .map(|block| block.page)
            .unwrap_or(self.page.id);
        let id = PageId(self.pages.iter().map(|page| page.id.0).max().unwrap_or(0) + 1);
        let last_order = self
            .pages
            .iter()
            .filter(|page| page.parent == Some(parent) && !page.template)
            .map(|page| page.order)
            .max();
        let page = Page {
            id,
            kind: Default::default(),
            title,
            parent: Some(parent),
            order: OrderKey::between(last_order, None).unwrap_or(OrderKey::FIRST),
            favorite: false,
            expanded: false,
            font: PageFont::default(),
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        };
        self.document.set_page_blocks(id, Vec::new());
        let Some(entry) = command::plan(
            &mut self.document,
            id,
            Command::AppendBlock {
                kind: BlockKind::Paragraph,
                text: String::new(),
            },
        ) else {
            self.document.drop_page(id);
            return Ok(None);
        };
        self.document.apply(&entry.apply);
        let mut changes = vec![
            Change::PageCreated(page.clone()),
            Change::RecordPageSet {
                id: record_id,
                page: Some(id),
            },
        ];
        changes.extend(entry.apply);
        self.persistence.record(changes);
        self.pages.push(page.clone());
        self.persistence.force_flush()?;
        Ok(Some(id))
    }

    /// Create one record from a view form. Every entered value is parsed before
    /// the document is changed, then the record, its template defaults, and
    /// all submitted cells are applied as one undoable history entry.
    pub fn submit_database_form(
        &mut self,
        block: BlockId,
        fields: &[(PropertyId, String)],
    ) -> Result<RecordId> {
        use quire_core::core::database::{CellValue, PropertyKind};

        if self.page.locked {
            bail!("当前页面已锁定，不能提交数据库表单");
        }
        let db = self
            .document
            .block(block)
            .and_then(|block| block.db_ref)
            .context("数据库块已不存在")?;
        let database = self.databases.database(db).context("数据库定义已不存在")?;

        let properties = self
            .databases
            .properties_of(db)
            .cloned()
            .collect::<Vec<_>>();
        let mut values = quire_core::core::database_template::cells_of(&database.template)
            .into_iter()
            .filter(|(property, _)| {
                properties.iter().any(|definition| {
                    definition.id == *property
                        && !definition.kind.is_computed()
                        && !definition.kind.is_derived()
                })
            })
            .collect::<Vec<_>>();
        for (property_id, text) in fields {
            if text.is_empty() {
                continue;
            }
            let property = properties
                .iter()
                .find(|property| property.id == *property_id)
                .context("表单字段不属于当前数据库")?;
            let kind = property.kind;
            if kind.is_computed() || kind.is_derived() {
                continue;
            }
            let value = match kind {
                PropertyKind::MultiSelect | PropertyKind::Files | PropertyKind::Relation => {
                    let items = text
                        .split([',', '，'])
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    quire_core::core::database_property::parse_many(kind, &property.config, &items)
                }
                _ => quire_core::core::database_property::parse_one(kind, &property.config, text),
            }
            .map_err(|error| anyhow::anyhow!("{}：{error}", property.name))?;
            if let Some(existing) = values.iter_mut().find(|(id, _)| *id == *property_id) {
                existing.1 = value;
            } else {
                values.push((*property_id, value));
            }
        }

        values.retain(|(_, value)| *value != CellValue::Empty);
        let record = RecordId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Records)?
                .saturating_add(1),
        );
        let ord = quire_core::core::types::OrderKey::between(self.repo.last_record_ord(db)?, None)
            .context("无法为新记录分配排序位置")?;
        let mut commands = vec![Command::AddDatabaseRecord { block, record, ord }];
        commands.extend(
            values
                .into_iter()
                .map(|(property, to)| Command::SetDatabaseCell {
                    block,
                    record,
                    property,
                    from: CellValue::Empty,
                    to,
                }),
        );
        self.end_typing();
        let changes = command::exec_all(
            &mut self.document,
            &mut self.history,
            self.page.id,
            commands,
        )
        .context("数据库表单未能生成有效的记录批次")?;
        self.apply_database_changes(&changes);
        self.persistence.record(changes);
        Ok(record)
    }

    pub fn delete_database_record(&mut self, block: BlockId, record: RecordId) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(row) = self.repo.record(record)? else {
            return Ok(false);
        };
        if row.db != db {
            return Ok(false);
        }
        if row.page.is_some() {
            bail!("该记录已关联页面，请从侧栏删除页面");
        }
        let values = self.repo.record_values(record)?;
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::DeleteDatabaseRecord {
                block,
                record: row,
                values,
                page: None,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn add_database_property(
        &mut self,
        block: BlockId,
        name: String,
        kind: quire_core::core::database::PropertyKind,
    ) -> Option<PropertyId> {
        if self.page.locked {
            return None;
        }
        let db = self.document.block(block)?.db_ref?;
        let id = PropertyId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Properties)
                .ok()?
                .saturating_add(1),
        );
        let last = self
            .databases
            .properties_of(db)
            .map(|property| property.ord)
            .max();
        let ord = OrderKey::between(last, None)?;
        let property = quire_core::core::database::Property {
            id,
            db,
            name,
            kind,
            config: String::new(),
            ord,
        };
        let entry = command::plan(
            &mut self.document,
            self.page.id,
            Command::AddDatabaseProperty {
                block,
                property: property.clone(),
            },
        )?;
        self.apply_entry(entry);
        self.databases.properties.push(property);
        let _ = self.persistence.force_flush();
        Some(id)
    }
    pub fn rename_database_property(
        &mut self,
        block: BlockId,
        property: PropertyId,
        name: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(current) = self
            .databases
            .properties
            .iter()
            .find(|candidate| candidate.id == property && candidate.db == db)
            .cloned()
        else {
            return Ok(false);
        };
        let name = name.trim();
        if name.is_empty() {
            bail!("属性名称不能为空");
        }
        if current.name == name {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::RenameDatabaseProperty {
                block,
                property,
                from: current.name,
                to: name.to_owned(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(property) = self
            .databases
            .properties
            .iter_mut()
            .find(|candidate| candidate.id == property)
        {
            property.name = name.to_owned();
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_property_kind(
        &mut self,
        block: BlockId,
        property: PropertyId,
        kind: quire_core::core::database::PropertyKind,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(current) = self
            .databases
            .properties
            .iter()
            .find(|candidate| candidate.id == property && candidate.db == db)
            .cloned()
        else {
            bail!("该列不属于此数据库");
        };
        if current.kind.is_title() {
            bail!("数据库的标题列决定每一行的名称");
        }
        if current.kind == kind {
            return Ok(false);
        }
        if current.kind == quire_core::core::database::PropertyKind::Relation {
            let relation = quire_core::core::database_relation::config_relation(&current.config);
            if relation.mirror.is_some()
                || self.databases.properties.iter().any(|candidate| {
                    candidate.kind == quire_core::core::database::PropertyKind::Relation
                        && quire_core::core::database_relation::config_relation(&candidate.config)
                            .mirror
                            == Some(property)
                })
            {
                bail!("此列被双向关系引用，请先清除反向指针");
            }
        }
        if self.databases.properties.iter().any(|candidate| {
            if candidate.kind != quire_core::core::database::PropertyKind::Rollup {
                return false;
            }
            let config = quire_core::core::database_rollup::config_rollup(&candidate.config);
            config.relation == Some(property) || config.column == Some(property)
        }) {
            bail!("有汇总列通过此列计算，请先移除该引用");
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabasePropertyKind {
                block,
                property,
                from: current.kind,
                to: kind,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(property) = self
            .databases
            .properties
            .iter_mut()
            .find(|candidate| candidate.id == property)
        {
            property.kind = kind;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_property_format(
        &mut self,
        block: BlockId,
        property: PropertyId,
        format: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(current) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        if !matches!(
            (current.kind, format),
            (
                quire_core::core::database::PropertyKind::Number,
                "plain" | "integer" | "percent"
            ) | (
                quire_core::core::database::PropertyKind::Date,
                "date" | "datetime"
            ) | (
                quire_core::core::database::PropertyKind::CreatedTime
                    | quire_core::core::database::PropertyKind::LastEditedTime,
                "date" | "datetime"
            )
        ) {
            bail!("该格式不适用于此列类型");
        }
        let mut config = quire_core::core::database_property::json::Json::parse(&current.config)
            .unwrap_or_else(
                |_| quire_core::core::database_property::json::Json::Object(Vec::new()),
            );
        let fields = match &mut config {
            quire_core::core::database_property::json::Json::Object(fields) => fields,
            _ => bail!("列配置不是对象"),
        };
        let value = quire_core::core::database_property::json::Json::Text(format.to_owned());
        if let Some((_, old)) = fields.iter_mut().find(|(key, _)| key == "format") {
            if *old == value {
                return Ok(false);
            }
            *old = value;
        } else {
            fields.push(("format".into(), value));
        }
        let config = config.to_text();
        self.apply_entry(Entry {
            apply: vec![Change::PropertyConfigSet {
                id: property,
                config: config.clone(),
            }],
            revert: vec![Change::PropertyConfigSet {
                id: property,
                config: current.config,
            }],
        });
        if let Some(definition) = self
            .databases
            .properties
            .iter_mut()
            .find(|definition| definition.id == property)
        {
            definition.config = config;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_formula(
        &mut self,
        block: BlockId,
        property: PropertyId,
        expression: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let properties = self
            .databases
            .properties_of(db)
            .cloned()
            .collect::<Vec<_>>();
        let Some(current) = properties.iter().find(|candidate| candidate.id == property) else {
            bail!("该列不属于此数据库");
        };
        if current.kind != quire_core::core::database::PropertyKind::Formula {
            bail!("公式只能配置在公式列上");
        }
        let resolve = |name: &str| {
            properties
                .iter()
                .find(|candidate| candidate.name == name)
                .map(|candidate| candidate.id)
        };
        let program = if expression.trim().is_empty() {
            None
        } else {
            Some(
                quire_core::core::database_formula::Program::parse(expression, resolve)
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?,
            )
        };
        if let Some(program) = &program {
            let would_cycle = quire_core::core::database_formula::would_cycle(
                property,
                program.deps(),
                |dependency| {
                    let dependency = properties
                        .iter()
                        .find(|candidate| candidate.id == dependency)?;
                    if dependency.kind != quire_core::core::database::PropertyKind::Formula {
                        return None;
                    }
                    let source =
                        quire_core::core::database_formula::config_formula(&dependency.config)?;
                    quire_core::core::database_formula::Program::parse(&source, resolve)
                        .ok()
                        .map(|program| program.deps().clone())
                },
            );
            if would_cycle {
                bail!("公式引用会形成循环");
            }
        }
        let from = current.config.clone();
        let to = quire_core::core::database_formula::config_set_formula(&from, expression);
        if from == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseFormula {
                block,
                property,
                from,
                to: to.clone(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(property) = self
            .databases
            .properties
            .iter_mut()
            .find(|candidate| candidate.id == property)
        {
            property.config = to;
        }
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn add_database_view(&mut self, block: BlockId) -> Option<ViewId> {
        if self.page.locked {
            return None;
        }
        let db = self.document.block(block)?.db_ref?;
        let id = ViewId(
            self.repo
                .max_id(quire_core::storage::database_store::DbTable::Views)
                .ok()?
                .saturating_add(1),
        );
        let last = self.databases.views_of(db).map(|view| view.ord).max()?;
        let ord = OrderKey::between(Some(last), None)?;
        let number = self.databases.views_of(db).count() + 1;
        let view = View {
            id,
            db,
            name: format!("表格 {number}"),
            layout: ViewLayout::Table,
            definition: String::new(),
            ord,
        };
        let entry = command::plan(
            &mut self.document,
            self.page.id,
            Command::AddDatabaseView {
                block,
                view: view.clone(),
            },
        )?;
        self.apply_entry(entry);
        self.databases.views.push(view);
        let _ = self.persistence.force_flush();
        Some(id)
    }
    pub fn rename_database_view(
        &mut self,
        block: BlockId,
        view_id: ViewId,
        name: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(current) = self
            .databases
            .views
            .iter()
            .find(|view| view.id == view_id && view.db == db)
            .cloned()
        else {
            bail!("该视图不属于此数据库");
        };
        let name = name.trim();
        if name.is_empty() {
            bail!("视图名称不能为空");
        }
        if current.name == name {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::RenameDatabaseView {
                block,
                view: view_id,
                from: current.name,
                to: name.to_owned(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(view) = self
            .databases
            .views
            .iter_mut()
            .find(|view| view.id == view_id)
        {
            view.name = name.to_owned();
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_view_definition(
        &mut self,
        block: BlockId,
        view_id: ViewId,
        definition: String,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(view) = self
            .databases
            .views
            .iter()
            .find(|view| view.id == view_id)
            .cloned()
        else {
            return Ok(false);
        };
        if view.definition == definition {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseViewDefinition {
                block,
                view: view_id,
                from: view.definition,
                to: definition.clone(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(view) = self
            .databases
            .views
            .iter_mut()
            .find(|view| view.id == view_id)
        {
            view.definition = definition;
        }
        Ok(true)
    }
    pub fn set_database_view_layout(
        &mut self,
        block: BlockId,
        view_id: ViewId,
        layout: ViewLayout,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(current) = self
            .databases
            .views
            .iter()
            .find(|view| view.id == view_id && view.db == db)
            .cloned()
        else {
            bail!("该视图不属于此数据库");
        };
        if current.layout == layout {
            return Ok(false);
        }
        self.apply_entry(Entry {
            apply: vec![Change::ViewLayoutSet {
                id: view_id,
                layout,
            }],
            revert: vec![Change::ViewLayoutSet {
                id: view_id,
                layout: current.layout,
            }],
        });
        if let Some(view) = self
            .databases
            .views
            .iter_mut()
            .find(|view| view.id == view_id)
        {
            view.layout = layout;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn add_database_property_option(
        &mut self,
        block: BlockId,
        property: PropertyId,
        name: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(db) = self.document.block(block).and_then(|block| block.db_ref) else {
            return Ok(false);
        };
        let Some(current) = self
            .databases
            .properties
            .iter()
            .find(|candidate| candidate.id == property && candidate.db == db)
            .cloned()
        else {
            bail!("该列不属于此数据库");
        };
        if !matches!(
            current.kind,
            quire_core::core::database::PropertyKind::Select
                | quire_core::core::database::PropertyKind::Status
                | quire_core::core::database::PropertyKind::MultiSelect
        ) {
            bail!("此列类型不支持选项");
        }
        let name = name.trim();
        if name.is_empty() {
            return Ok(false);
        }
        let mut options =
            quire_core::core::database_property::PropertyOptions::from_config(&current.config);
        let before_len = options.len();
        options.option_named(name);
        if options.len() == before_len {
            return Ok(false);
        }
        let config = options.to_config();
        self.apply_entry(Entry {
            apply: vec![Change::PropertyConfigSet {
                id: property,
                config: config.clone(),
            }],
            revert: vec![Change::PropertyConfigSet {
                id: property,
                config: current.config,
            }],
        });
        if let Some(property) = self
            .databases
            .properties
            .iter_mut()
            .find(|candidate| candidate.id == property)
        {
            property.config = config;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_property_option_cell(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        option_id: Option<u64>,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(definition) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        if !matches!(
            definition.kind,
            quire_core::core::database::PropertyKind::Select
                | quire_core::core::database::PropertyKind::Status
        ) {
            bail!("此列不是单选或状态类型");
        }
        let to = match option_id {
            Some(id) => {
                let options = quire_core::core::database_property::PropertyOptions::from_config(
                    &definition.config,
                );
                let option = options
                    .get(quire_core::core::database_property::OptionId(id))
                    .ok_or_else(|| anyhow::anyhow!("该选项不存在"))?;
                quire_core::core::database::CellValue::Text(option.id.to_string())
            }
            None => quire_core::core::database::CellValue::Empty,
        };
        let from = self.repo.cell(record, property)?;
        if from == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseCell {
                block,
                record,
                property,
                from,
                to,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn set_database_relation_target(
        &mut self,
        block: BlockId,
        property: PropertyId,
        target: Option<DatabaseId>,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(current) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        if current.kind != quire_core::core::database::PropertyKind::Relation {
            bail!("此列不是关联类型");
        }
        if let Some(target) = target.filter(|target| {
            !self
                .databases
                .databases
                .iter()
                .any(|database| database.id == *target)
        }) {
            bail!("目标数据库不存在：{target}");
        }
        let old = quire_core::core::database_relation::config_relation(&current.config);
        if old.mirror.is_some() {
            bail!("该关联含双向配置，不能从单向设置器修改");
        }
        if old.target.is_some() && old.target != target {
            bail!("关联目标配置后不可直接更换；请新建关联列");
        }
        let to =
            quire_core::core::database_relation::config_set_relation(&current.config, target, None);
        if current.config == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetRelationConfig {
                block,
                property,
                from: current.config.clone(),
                to: to.clone(),
                mirrors: Vec::new(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(definition) = self
            .databases
            .properties
            .iter_mut()
            .find(|definition| definition.id == property)
        {
            definition.config = to;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_relation_mirror(
        &mut self,
        block: BlockId,
        property: PropertyId,
        mirror: PropertyId,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let current = self
            .session_database_property(block, property)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("关联列不存在"))?;
        if current.kind != quire_core::core::database::PropertyKind::Relation {
            bail!("此列不是关联类型");
        }
        let forward = quire_core::core::database_relation::config_relation(&current.config);
        let target = forward
            .target
            .ok_or_else(|| anyhow::anyhow!("请先配置目标数据库"))?;
        let candidate = self
            .databases
            .properties
            .iter()
            .find(|p| p.id == mirror)
            .ok_or_else(|| anyhow::anyhow!("反向关联列不存在"))?;
        let back = quire_core::core::database_relation::config_relation(&candidate.config);
        let facts = quire_core::core::database_relation::ColumnFacts {
            kind: candidate.kind,
            db: candidate.db,
            target: back.target,
            mirror: back.mirror,
        };
        quire_core::core::database_relation::check_pair(
            property, current.db, target, mirror, &facts,
        )
        .map_err(|reason| anyhow::anyhow!(reason.message()))?;
        let from = current.config.clone();
        let to = quire_core::core::database_relation::config_set_relation(
            &from,
            Some(target),
            Some(mirror),
        );
        let mirror_to = quire_core::core::database_relation::config_set_relation(
            &candidate.config,
            Some(current.db),
            Some(property),
        );
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetRelationConfig {
                block,
                property,
                from,
                to: to.clone(),
                mirrors: vec![(mirror, candidate.config.clone(), mirror_to.clone())],
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        for definition in &mut self.databases.properties {
            if definition.id == property {
                definition.config = to.clone();
            }
            if definition.id == mirror {
                definition.config = mirror_to.clone();
            }
        }
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn set_database_relation_cell(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        targets: &[RecordId],
    ) -> Result<bool> {
        use quire_core::core::database::CellValue;
        if self.page.locked {
            return Ok(false);
        }
        let Some(definition) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        if definition.kind != quire_core::core::database::PropertyKind::Relation {
            bail!("此列不是关联类型");
        }
        let config = quire_core::core::database_relation::config_relation(&definition.config);
        let target_db = config
            .target
            .ok_or_else(|| anyhow::anyhow!("请先配置目标数据库"))?;
        let source = self
            .repo
            .record(record)?
            .ok_or_else(|| anyhow::anyhow!("当前记录不存在"))?;
        if source.db != definition.db {
            bail!("当前记录不属于关联列所在数据库");
        }
        let mut ids = Vec::with_capacity(targets.len());
        for target in targets {
            let row = self
                .repo
                .record(*target)?
                .ok_or_else(|| anyhow::anyhow!("目标记录不存在"))?;
            if row.db != target_db {
                bail!("目标记录不属于所选数据库");
            }
            ids.push(target.0.to_string());
        }
        ids.sort();
        ids.dedup();
        let from = self.repo.cell(record, property)?;
        let to = if ids.is_empty() {
            CellValue::Empty
        } else {
            CellValue::Items(ids)
        };
        if from == to {
            return Ok(false);
        }
        let mut mirrors = Vec::new();
        if let Some(mirror) = config.mirror {
            let mirror_definition = self
                .databases
                .properties
                .iter()
                .find(|candidate| candidate.id == mirror)
                .ok_or_else(|| anyhow::anyhow!("反向关联列不存在"))?;
            let mut changed = std::collections::BTreeSet::new();
            if let CellValue::Items(old_ids) = &from {
                for id in old_ids {
                    if let Ok(id) = id.parse::<u64>() {
                        changed.insert(RecordId(id));
                    }
                }
            }
            changed.extend(targets.iter().copied());
            for target in changed {
                let before = self.repo.cell(target, mirror)?;
                let mut ids = match &before {
                    CellValue::Items(ids) => ids.clone(),
                    _ => Vec::new(),
                };
                let source_id = record.0.to_string();
                if targets.contains(&target) {
                    if !ids.contains(&source_id) {
                        ids.push(source_id);
                    }
                } else {
                    ids.retain(|id| id != &source_id);
                }
                ids.sort();
                ids.dedup();
                let after = if ids.is_empty() {
                    CellValue::Empty
                } else {
                    CellValue::Items(ids)
                };
                if before != after {
                    mirrors.push((target, mirror_definition.id, before, after));
                }
            }
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetRelation {
                block,
                record,
                property,
                from,
                to,
                mirrors,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn set_database_rollup(
        &mut self,
        block: BlockId,
        property: PropertyId,
        relation: Option<PropertyId>,
        column: Option<PropertyId>,
        aggregate: quire_core::core::database_rollup::Aggregate,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(current) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        if current.kind != quire_core::core::database::PropertyKind::Rollup {
            bail!("此列不是汇总类型");
        }
        let relation_property = relation.and_then(|id| {
            self.databases
                .properties
                .iter()
                .find(|candidate| candidate.id == id)
        });
        if relation_property.is_some_and(|relation| relation.db != current.db) {
            bail!("汇总所用关联列必须属于当前数据库");
        }
        let relation_config = relation_property
            .map(|relation| quire_core::core::database_relation::config_relation(&relation.config));
        let target_db = relation_config.and_then(|config| config.target);
        let column_property = column.and_then(|id| {
            self.databases
                .properties
                .iter()
                .find(|candidate| candidate.id == id)
        });
        if aggregate.reads_column() && column.is_none() {
            bail!("此聚合方式需要选择目标列");
        }
        let facts = quire_core::core::database_rollup::RollupFacts {
            relation_kind: relation_property
                .map_or(quire_core::core::database::PropertyKind::Text, |property| {
                    property.kind
                }),
            relation_target: target_db,
            column_kind: column_property
                .map_or(quire_core::core::database::PropertyKind::Text, |property| {
                    property.kind
                }),
            column_is_in_target: match (target_db, column_property) {
                (Some(target), Some(property)) => property.db == target,
                (_, None) => !aggregate.reads_column(),
                _ => false,
            },
        };
        quire_core::core::database_rollup::check_config(&facts)
            .map_err(|error| anyhow::anyhow!(error.message()))?;
        let from = current.config.clone();
        let to = quire_core::core::database_rollup::config_set_rollup(
            &from, relation, column, aggregate,
        );
        if from == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseRollup {
                block,
                property,
                from,
                to: to.clone(),
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        if let Some(definition) = self
            .databases
            .properties
            .iter_mut()
            .find(|definition| definition.id == property)
        {
            definition.config = to;
        }
        self.persistence.force_flush()?;
        Ok(true)
    }
    pub fn set_database_cell_many(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        inputs: &[String],
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(definition) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        let from = self.repo.cell(record, property)?;
        let to = quire_core::core::database_property::parse_many(
            definition.kind,
            &definition.config,
            inputs,
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if from == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseCell {
                block,
                record,
                property,
                from,
                to,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn import_database_file(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        path: &Path,
    ) -> Result<bool> {
        self.import_database_files(block, record, property, &[path.to_path_buf()])
    }
    pub fn import_database_files(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        paths: &[PathBuf],
    ) -> Result<bool> {
        use quire_core::core::database::{CellValue, PropertyKind};
        if self.page.locked {
            return Ok(false);
        }
        if paths.is_empty() {
            return Ok(false);
        }
        let definition = self
            .session_database_property(block, property)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("文件列不存在"))?;
        if definition.kind != PropertyKind::Files {
            bail!("此列不是文件类型");
        }
        let row = self
            .repo
            .record(record)?
            .ok_or_else(|| anyhow::anyhow!("数据库记录不存在"))?;
        if row.db != definition.db {
            bail!("记录不属于此文件列所在数据库");
        }
        let from = self.repo.cell(record, property)?;
        let mut ids = match &from {
            CellValue::Items(ids) => ids.clone(),
            _ => Vec::new(),
        };
        let mut imported = Vec::with_capacity(paths.len());
        for path in paths {
            let id = AttachmentId(self.next_attachment_id);
            self.next_attachment_id = self.next_attachment_id.saturating_add(1);
            let attachment = self
                .attachment_store
                .import_any_file(id, path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            ids.push(id.as_u64().to_string());
            imported.push(attachment);
        }
        let to = quire_core::core::database_property::parse_many(
            PropertyKind::Files,
            &definition.config,
            &ids,
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let Some(mut entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseCell {
                block,
                record,
                property,
                from,
                to,
            },
        ) else {
            bail!("无法写入文件列");
        };
        for attachment in imported.into_iter().rev() {
            self.attachments
                .insert(attachment.id.as_u64(), attachment.clone());
            entry.apply.insert(0, Change::AttachmentAdded(attachment));
        }
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    pub fn set_database_cell(
        &mut self,
        block: BlockId,
        record: RecordId,
        property: PropertyId,
        input: &str,
    ) -> Result<bool> {
        if self.page.locked {
            return Ok(false);
        }
        let Some(definition) = self.session_database_property(block, property).cloned() else {
            return Ok(false);
        };
        let from = self.repo.cell(record, property)?;
        let to = quire_core::core::database_property::parse_one(
            definition.kind,
            &definition.config,
            input,
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if from == to {
            return Ok(false);
        }
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetDatabaseCell {
                block,
                record,
                property,
                from,
                to,
            },
        ) else {
            return Ok(false);
        };
        self.apply_entry(entry);
        self.persistence.force_flush()?;
        self.refresh_databases();
        Ok(true)
    }
    fn session_database_property(
        &self,
        block: BlockId,
        property: PropertyId,
    ) -> Option<&quire_core::core::database::Property> {
        let db = self.document.block(block)?.db_ref?;
        self.databases
            .properties_of(db)
            .find(|candidate| candidate.id == property)
    }
    pub fn refresh_databases(&mut self) {
        if let Ok(catalog) = self.repo.load_databases() {
            self.databases = catalog;
        }
    }
    pub fn import_attachment(
        &mut self,
        after: BlockId,
        path: &Path,
        image: bool,
    ) -> Result<BlockId> {
        let id = AttachmentId(self.next_attachment_id);
        self.next_attachment_id = self.next_attachment_id.saturating_add(1);
        let attachment = if image {
            self.attachment_store
                .import_file(id, path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
        } else {
            self.attachment_store
                .import_any_file(id, path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
        };
        self.attachments.insert(id.as_u64(), attachment.clone());
        self.execute(if image {
            Command::InsertImage {
                id: after,
                attachment,
            }
        } else {
            Command::InsertFile {
                id: after,
                attachment,
            }
        });
        self.blocks()
            .iter()
            .find(|block| block.attachment == Some(id))
            .map(|block| block.id)
            .ok_or_else(|| anyhow::anyhow!("core rejected the attachment insertion"))
    }
    pub fn convert_block_to_attachment(
        &mut self,
        block: BlockId,
        path: &Path,
        image: bool,
        replace_text: Option<String>,
    ) -> Result<()> {
        if self.page.locked || !self.editable(block) {
            bail!("此位置不可转换为附件");
        }
        let id = AttachmentId(self.next_attachment_id);
        self.next_attachment_id = self.next_attachment_id.saturating_add(1);
        let attachment = if image {
            self.attachment_store
                .import_file(id, path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
        } else {
            self.attachment_store
                .import_any_file(id, path)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
        };
        self.attachments.insert(id.as_u64(), attachment.clone());
        let mut commands = Vec::with_capacity(2);
        if let Some(text) = replace_text {
            commands.push(Command::ReplaceText { id: block, text });
        }
        commands.push(if image {
            Command::SetBlockImage {
                id: block,
                attachment: attachment.clone(),
            }
        } else {
            Command::SetBlockFile {
                id: block,
                attachment: attachment.clone(),
            }
        });
        let Some(changes) = command::exec_all(
            &mut self.document,
            &mut self.history,
            self.page.id,
            commands,
        ) else {
            self.attachment_store.remove(&attachment);
            self.attachments.remove(&id.as_u64());
            bail!("core rejected the attachment conversion");
        };
        self.persistence.record(changes);
        if self
            .document
            .block(block)
            .is_none_or(|stored| stored.attachment != Some(id))
        {
            bail!("core rejected the attachment conversion");
        }
        Ok(())
    }
    pub fn import_clipboard_image(
        &mut self,
        after: BlockId,
        bytes: &[u8],
    ) -> anyhow::Result<BlockId> {
        if self.page.locked || !self.editable(after) {
            bail!("此位置不可插入图片");
        }
        let id = AttachmentId(self.next_attachment_id);
        self.next_attachment_id = self.next_attachment_id.saturating_add(1);
        let attachment = self
            .attachment_store
            .import_bytes(id, "clipboard-image", bytes)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        self.attachments.insert(id.as_u64(), attachment.clone());
        self.execute(Command::InsertImage {
            id: after,
            attachment,
        });
        self.blocks()
            .iter()
            .find(|block| block.attachment == Some(id))
            .map(|block| block.id)
            .ok_or_else(|| anyhow::anyhow!("core rejected the clipboard image"))
    }
    pub fn attachment_display_path(&self, id: AttachmentId) -> Option<PathBuf> {
        self.attachments
            .get(&id.as_u64())
            .map(|attachment| self.attachment_store.display_path(attachment))
    }
    pub fn attachment_path(&self, id: AttachmentId) -> Option<PathBuf> {
        self.attachments
            .get(&id.as_u64())
            .map(|attachment| self.attachment_store.stored_path(attachment))
    }
    pub fn attachment_save_name(&self, id: AttachmentId) -> Option<String> {
        self.attachments
            .get(&id.as_u64())
            .map(|attachment| self.attachment_store.save_name(attachment))
    }
    pub fn export_attachment(&self, id: AttachmentId, target: &Path) -> Result<()> {
        let attachment = self
            .attachments
            .get(&id.as_u64())
            .ok_or_else(|| anyhow::anyhow!("附件元数据不存在"))?;
        self.attachment_store
            .export_to(attachment, target)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }
    pub fn set_page_cover_from(&mut self, path: &Path) -> Result<()> {
        if self.page.locked {
            bail!("此页面已锁定");
        }
        let id = AttachmentId(self.next_attachment_id);
        self.next_attachment_id = self.next_attachment_id.saturating_add(1);
        let attachment = self
            .attachment_store
            .import_file(id, path)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        self.attachments.insert(id.as_u64(), attachment.clone());
        self.page.cover = Some(id);
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == self.page.id) {
            page.cover = Some(id);
        }
        self.persistence.record(vec![
            Change::AttachmentAdded(attachment),
            Change::PageCoverSet {
                id: self.page.id,
                cover: Some(id),
            },
        ]);
        Ok(())
    }
    pub fn clear_page_cover(&mut self) {
        if self.page.locked || self.page.cover.is_none() {
            return;
        }
        self.page.cover = None;
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == self.page.id) {
            page.cover = None;
        }
        self.persistence.record(vec![Change::PageCoverSet {
            id: self.page.id,
            cover: None,
        }]);
    }
    pub fn select_page(&mut self, id: PageId) -> bool {
        self.end_typing();
        let Some(page) = self
            .pages
            .iter()
            .find(|p| p.id == id && !p.template)
            .cloned()
        else {
            return false;
        };
        self.page = page;
        self.ensure_page_has_block();
        true
    }
    pub fn create_page(&mut self, parent: Option<PageId>) -> PageId {
        self.create_page_of_kind(parent, PageKind::Document)
    }
    /// A board is a page-kind peer from the moment it exists: no document
    /// body, no later "turn this page into a board" step. The board row is
    /// only the type-specific content record of this page.
    pub fn create_board_page(&mut self, parent: Option<PageId>) -> PageId {
        let id = self.create_page_of_kind(parent, PageKind::Board);
        if let Some(changes) = self.boards.create_board(id, board_now_millis()) {
            self.persistence.record(changes);
        }
        id
    }
    fn create_page_of_kind(&mut self, parent: Option<PageId>, kind: PageKind) -> PageId {
        self.end_typing();
        let parent = parent.filter(|id| {
            self.pages
                .iter()
                .any(|page| page.id == *id && !page.template)
        });
        let id = PageId(self.pages.iter().map(|p| p.id.0).max().unwrap_or(0) + 1);
        let last_order = self
            .pages
            .iter()
            .filter(|p| p.parent == parent && !p.template)
            .map(|p| p.order)
            .max();
        let page = Page {
            id,
            kind,
            title: if kind.is_board() {
                "未命名画板".into()
            } else {
                "未命名".into()
            },
            parent,
            order: OrderKey::between(last_order, None).unwrap_or(OrderKey::FIRST),
            favorite: false,
            expanded: true,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        };
        self.persistence
            .record(vec![Change::PageCreated(page.clone())]);
        self.document.set_page_blocks(id, Vec::new());
        self.pages.push(page.clone());
        let parent_id = page.parent;
        self.page = page;
        self.ensure_page_has_block();
        if let Some(parent_id) = parent_id {
            // A child page is content of its parent: the sidebar flow, the
            // body row and the database record all agree it belongs there.
            self.ensure_child_page_block(parent_id, id);
        }
        id
    }
    /// Create a child page, give it a title, then return to whatever page was
    /// open before. A board node is a real page, so creating one from a board
    /// must add that page to the tree without navigating away from the board.
    pub fn create_child_page_and_return(
        &mut self,
        parent: PageId,
        title: String,
    ) -> Option<PageId> {
        if !self
            .pages
            .iter()
            .any(|page| page.id == parent && !page.template)
        {
            return None;
        }
        let previous = self.page.id;
        let id = self.create_page(Some(parent));
        let title = title.trim().chars().take(120).collect::<String>();
        if !title.is_empty() {
            self.set_page_title(title);
        }
        if !self.select_page(previous) {
            return None;
        }
        Some(id)
    }
    pub fn import_markdown(&mut self, title: String, source: &str) -> PageId {
        self.import_markdown_under(title, source, None)
    }
    pub fn import_markdown_under(
        &mut self,
        title: String,
        source: &str,
        parent: Option<PageId>,
    ) -> PageId {
        self.end_typing();
        let parent = parent.filter(|id| {
            self.pages
                .iter()
                .any(|page| page.id == *id && !page.template)
        });
        let id = PageId(self.pages.iter().map(|page| page.id.0).max().unwrap_or(0) + 1);
        let last_order = self
            .pages
            .iter()
            .filter(|page| page.parent == parent && !page.template)
            .map(|page| page.order)
            .max();
        let page = Page {
            id,
            kind: Default::default(),
            title,
            parent,
            order: OrderKey::between(last_order, None).unwrap_or(OrderKey::FIRST),
            favorite: false,
            expanded: true,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        };
        let changes = {
            let mut allocate = || self.document.alloc_block_id();
            quire_core::services::import_service::import_markdown(source, &page, &mut allocate)
        };
        self.document.apply(&changes);
        self.persistence.record(changes);
        self.pages.push(page.clone());
        self.pages.sort_by_key(|page| (page.parent, page.order));
        let parent_id = page.parent;
        self.page = page;
        self.ensure_page_has_block();
        if let Some(parent_id) = parent_id {
            self.ensure_child_page_block(parent_id, id);
        }
        id
    }
    pub fn replace_page_markdown(&mut self, id: PageId, source: &str) -> Result<()> {
        self.end_typing();
        let page = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("找不到页面 {}", id.0))?;
        if page.locked {
            bail!("页面 {} 已锁定", id.0);
        }
        let previous = self.document.page_blocks(id).to_vec();
        let exported = quire_core::services::export_service::export_page(&previous);
        let parsed = quire_core::services::import_service::parse_markdown(&exported);
        let empty_seed = previous.len() == 1
            && previous[0].kind == BlockKind::Paragraph
            && previous[0].text.is_empty();
        let markdown_round_trips = (parsed.len() == previous.len()
            && parsed.iter().zip(&previous).all(|(parsed, block)| {
                parsed.kind == block.kind
                    && parsed.text == block.text
                    && parsed.checked == block.checked
                    && parsed.marks == block.marks
                    && parsed.lang == block.lang
            }))
            || (parsed.is_empty() && empty_seed);
        let safe_blocks = previous.iter().all(|block| {
            block.parent.is_none()
                && matches!(
                    block.kind,
                    BlockKind::Paragraph
                        | BlockKind::Heading1
                        | BlockKind::Heading2
                        | BlockKind::Heading3
                        | BlockKind::Bullet
                        | BlockKind::Numbered
                        | BlockKind::Todo
                        | BlockKind::Quote
                        | BlockKind::Code
                        | BlockKind::Divider
                        | BlockKind::Math
                )
                && block.color == ColorKind::Default
                && block.background == ColorKind::Default
                && !block.folded
                && block.attachment.is_none()
                && block.page_ref.is_none()
                && block.sync_ref.is_none()
                && block.db_ref.is_none()
        });
        if !safe_blocks || !markdown_round_trips {
            bail!("页面含 Markdown 无法完整往返的块或样式；为避免丢失内容，拒绝整页替换");
        }
        let imported = {
            let mut allocate = || self.document.alloc_block_id();
            quire_core::services::import_service::import_markdown(source, &page, &mut allocate)
        };
        let inserted = imported
            .into_iter()
            .filter_map(|change| match change {
                Change::BlockInserted(block) => Some(block),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut apply = previous
            .iter()
            .filter(|block| block.parent.is_none())
            .map(|block| Change::BlockDeleted { id: block.id })
            .collect::<Vec<_>>();
        apply.extend(inserted.iter().cloned().map(Change::BlockInserted));
        if apply.is_empty() {
            return Ok(());
        }
        let mut revert = inserted
            .iter()
            .filter(|block| block.parent.is_none())
            .map(|block| Change::BlockDeleted { id: block.id })
            .collect::<Vec<_>>();
        revert.extend(previous.into_iter().map(Change::BlockInserted));
        self.document.apply(&apply);
        self.persistence.record(apply.clone());
        self.history.push(id, Entry { apply, revert });
        Ok(())
    }
    /// Replace one plain text block without round-tripping the whole page
    /// through Markdown. Rich text, child blocks and non-text entities are
    /// rejected so the operation cannot discard structure or formatting.
    pub fn replace_plain_page_block_text(
        &mut self,
        page_id: PageId,
        block_id: BlockId,
        text: String,
    ) -> Result<()> {
        let page = self
            .pages
            .iter()
            .find(|page| page.id == page_id && !page.template)
            .ok_or_else(|| anyhow::anyhow!("找不到页面 {}", page_id.0))?;
        if page.locked {
            bail!("页面 {} 已锁定", page_id.0);
        }
        let blocks = self.document.page_blocks(page_id);
        let block = blocks
            .iter()
            .find(|block| block.id == block_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("页面 {} 中找不到块 {}", page_id.0, block_id.0))?;
        if !matches!(
            block.kind,
            BlockKind::Paragraph
                | BlockKind::Heading1
                | BlockKind::Heading2
                | BlockKind::Heading3
                | BlockKind::Bullet
                | BlockKind::Numbered
                | BlockKind::Todo
                | BlockKind::Quote
                | BlockKind::Code
        ) || !block.marks.is_empty()
            || block.color != ColorKind::Default
            || block.background != ColorKind::Default
            || block.page_ref.is_some()
            || block.attachment.is_some()
            || block.db_ref.is_some()
            || block.sync_ref.is_some()
            || block.folded
            || blocks
                .iter()
                .any(|candidate| candidate.parent == Some(block_id))
        {
            bail!("该块包含格式、引用或子结构；为保护内容，拒绝直接替换");
        }

        let current_page = self.page.id;
        if !self.select_page(page_id) {
            bail!("无法打开页面 {}", page_id.0);
        }
        self.execute(Command::ReplaceText { id: block_id, text });
        let _ = self.select_page(current_page);
        Ok(())
    }
    pub fn duplicate_page(&mut self, id: PageId) -> Option<PageId> {
        self.end_typing();
        let original = self.pages.iter().find(|page| page.id == id)?.clone();
        if original.template {
            return None;
        }
        let new_id = PageId(
            self.pages
                .iter()
                .map(|page| page.id.0)
                .max()?
                .checked_add(1)?,
        );
        let siblings = self
            .pages
            .iter()
            .filter(|page| page.parent == original.parent && !page.template)
            .collect::<Vec<_>>();
        let next_order = siblings
            .iter()
            .position(|page| page.id == original.id)
            .and_then(|index| siblings.get(index + 1).map(|page| page.order));
        let order = OrderKey::between(Some(original.order), next_order).or_else(|| {
            siblings
                .iter()
                .map(|page| page.order)
                .max()
                .and_then(|last| OrderKey::between(Some(last), None))
        })?;
        let mut duplicate = original.clone();
        duplicate.id = new_id;
        duplicate.title = format!("{} 副本", original.title);
        duplicate.order = order;
        duplicate.favorite = false;
        duplicate.expanded = true;
        duplicate.locked = false;

        let source_blocks = self.document.page_blocks(id).to_vec();
        let mut id_map = BTreeMap::new();
        let mut copies = Vec::with_capacity(source_blocks.len());
        for block in source_blocks {
            let fresh_id = self.document.alloc_block_id();
            id_map.insert(block.id, fresh_id);
            let mut copy = block;
            copy.id = fresh_id;
            copy.page = new_id;
            copies.push(copy);
        }
        for block in &mut copies {
            if let Some(parent) = block.parent {
                block.parent = id_map.get(&parent).copied();
            }
        }

        let mut changes = Vec::with_capacity(copies.len() + 2);
        changes.push(Change::PageCreated(duplicate.clone()));
        changes.extend(copies.iter().cloned().map(Change::BlockInserted));
        if let Some(parent) = duplicate.parent
            && let Some(parent_page) = self.pages.iter_mut().find(|page| page.id == parent)
            && !parent_page.expanded
        {
            parent_page.expanded = true;
            changes.push(Change::PageExpandedSet {
                id: parent,
                expanded: true,
            });
        }
        self.document.apply(&changes);
        if original.kind.is_board()
            && let Some(source) = self
                .boards
                .board_for_page(id)
                .map(|board| board.uuid.clone())
            && let Some(board_changes) =
                self.boards
                    .duplicate_board(&source, new_id, board_now_millis())
        {
            changes.extend(board_changes);
        }
        self.persistence.record(changes);
        self.pages.push(duplicate.clone());
        self.pages.sort_by_key(|page| (page.parent, page.order));
        let parent_id = duplicate.parent;
        self.page = duplicate;
        self.ensure_page_has_block();
        if let Some(parent_id) = parent_id {
            self.ensure_child_page_block(parent_id, new_id);
        }
        Some(new_id)
    }

    pub fn templates(&self) -> Vec<Page> {
        let mut templates = self
            .pages
            .iter()
            .filter(|page| page.template)
            .cloned()
            .collect::<Vec<_>>();
        templates.sort_by_key(|page| page.order);
        templates
    }

    pub fn save_page_as_template(&mut self, title: String) -> Option<PageId> {
        if self.page.locked || title.trim().is_empty() {
            return None;
        }
        self.end_typing();
        let id = PageId(
            self.pages
                .iter()
                .map(|page| page.id.0)
                .max()?
                .checked_add(1)?,
        );
        let order = OrderKey::between(
            self.pages
                .iter()
                .filter(|page| page.template)
                .map(|page| page.order)
                .max(),
            None,
        )?;
        let page = Page {
            id,
            kind: Default::default(),
            title: title.trim().to_owned(),
            parent: None,
            order,
            favorite: false,
            expanded: false,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: true,
        };
        let source = self.document.page_blocks(self.page.id).to_vec();
        let mut id_map = BTreeMap::new();
        let mut copies = Vec::with_capacity(source.len());
        for block in source {
            let source_id = block.id;
            let mut copy = block;
            copy.id = self.document.alloc_block_id();
            copy.page = id;
            id_map.insert(source_id, copy.id);
            copies.push(copy);
        }
        for block in &mut copies {
            if let Some(parent) = block.parent {
                block.parent = id_map.get(&parent).copied();
            }
        }
        let mut changes = vec![Change::PageCreated(page.clone())];
        changes.extend(copies.iter().cloned().map(Change::BlockInserted));
        self.document.apply(&changes);
        self.persistence.record(changes);
        self.pages.push(page);
        self.pages.sort_by_key(|page| (page.parent, page.order));
        Some(id)
    }

    pub fn import_markdown_as_template(&mut self, title: String, source: &str) -> Option<PageId> {
        let title = title.trim();
        if title.is_empty() {
            return None;
        }
        self.end_typing();
        let id = PageId(
            self.pages
                .iter()
                .map(|page| page.id.0)
                .max()?
                .checked_add(1)?,
        );
        let order = OrderKey::between(
            self.pages
                .iter()
                .filter(|page| page.template)
                .map(|page| page.order)
                .max(),
            None,
        )?;
        let page = Page {
            id,
            kind: Default::default(),
            title: title.to_owned(),
            parent: None,
            order,
            favorite: false,
            expanded: false,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: true,
        };
        let changes = {
            let mut allocate = || self.document.alloc_block_id();
            quire_core::services::import_service::import_markdown(source, &page, &mut allocate)
        };
        self.document.apply(&changes);
        self.persistence.record(changes);
        self.pages.push(page);
        self.pages.sort_by_key(|page| (page.parent, page.order));
        Some(id)
    }

    pub fn create_page_from_template(
        &mut self,
        template_id: PageId,
        title: Option<String>,
    ) -> Option<PageId> {
        self.end_typing();
        let source_page = self
            .pages
            .iter()
            .find(|page| page.id == template_id && page.template)?
            .clone();
        let id = PageId(
            self.pages
                .iter()
                .map(|page| page.id.0)
                .max()?
                .checked_add(1)?,
        );
        let order = OrderKey::between(
            self.pages
                .iter()
                .filter(|page| !page.template && page.parent.is_none())
                .map(|page| page.order)
                .max(),
            None,
        )?;
        let mut page = source_page;
        page.id = id;
        page.title = title
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(page.title);
        page.parent = None;
        page.order = order;
        page.favorite = false;
        page.expanded = true;
        page.locked = false;
        page.template = false;
        let source = self.document.page_blocks(template_id).to_vec();
        let mut id_map = BTreeMap::new();
        let mut copies = Vec::with_capacity(source.len());
        for block in source {
            let source_id = block.id;
            let mut copy = block;
            copy.id = self.document.alloc_block_id();
            copy.page = id;
            id_map.insert(source_id, copy.id);
            copies.push(copy);
        }
        for block in &mut copies {
            if let Some(parent) = block.parent {
                block.parent = id_map.get(&parent).copied();
            }
        }
        let mut changes = vec![Change::PageCreated(page.clone())];
        changes.extend(copies.iter().cloned().map(Change::BlockInserted));
        self.document.apply(&changes);
        self.persistence.record(changes);
        self.pages.push(page.clone());
        self.pages.sort_by_key(|page| (page.parent, page.order));
        self.page = page;
        self.ensure_page_has_block();
        Some(id)
    }

    pub fn insert_template(
        &mut self,
        template_id: PageId,
        anchor: Option<BlockId>,
    ) -> Option<BlockId> {
        if self.page.locked {
            return None;
        }
        let template = self
            .pages
            .iter()
            .find(|page| page.id == template_id && page.template)?;
        let blocks = self.document.page_blocks(template.id).to_vec();
        if blocks.is_empty() {
            return None;
        }
        let anchor = anchor.filter(|id| {
            self.document
                .block(*id)
                .is_some_and(|block| block.page == self.page.id)
        });
        let replace_blank = anchor.is_some_and(|id| {
            self.document.block(id).is_some_and(|block| {
                block.parent.is_none()
                    && block.kind == BlockKind::Paragraph
                    && block.text.is_empty()
                    && self
                        .document
                        .page_blocks(self.page.id)
                        .iter()
                        .all(|candidate| candidate.parent != Some(id))
            })
        });
        self.end_typing();
        let mut commands = vec![Command::InsertForest { anchor, blocks }];
        if replace_blank {
            commands.push(Command::DeleteBlock { id: anchor? });
        }
        let changes = command::exec_all(
            &mut self.document,
            &mut self.history,
            self.page.id,
            commands,
        )?;
        let first = changes.iter().find_map(|change| match change {
            Change::BlockInserted(block) if block.parent.is_none() => Some(block.id),
            _ => None,
        });
        self.persistence.record(changes);
        first
    }

    pub fn delete_template(&mut self, template_id: PageId) -> bool {
        if !self
            .pages
            .iter()
            .any(|page| page.id == template_id && page.template)
        {
            return false;
        }
        self.end_typing();
        self.document.drop_page(template_id);
        self.pages.retain(|page| page.id != template_id);
        if let Some(board) = self
            .boards
            .board_for_page(template_id)
            .map(|board| board.uuid.clone())
        {
            self.boards.delete_board(&board);
        }
        self.persistence
            .record(vec![Change::PageDeleted { id: template_id }]);
        true
    }

    pub fn duplicate_block(&mut self, id: BlockId) -> Option<BlockId> {
        if self.page.locked {
            return None;
        }
        self.end_typing();
        let kind = self.document.block(id)?.kind;
        let source = self.blocks().to_vec();
        let mut subtree = HashSet::from([id]);
        loop {
            let descendants = source
                .iter()
                .filter(|block| block.parent.is_some_and(|parent| subtree.contains(&parent)))
                .map(|block| block.id)
                .filter(|block| !subtree.contains(block))
                .collect::<Vec<_>>();
            if descendants.is_empty() {
                break;
            }
            subtree.extend(descendants);
        }
        let forest = source
            .into_iter()
            .filter(|block| subtree.contains(&block.id))
            .collect::<Vec<_>>();
        let existing = self
            .blocks()
            .iter()
            .map(|block| block.id)
            .collect::<HashSet<_>>();
        let command = if forest.len() > 1 && !matches!(kind, BlockKind::Table | BlockKind::Columns)
        {
            Command::InsertForest {
                anchor: Some(id),
                blocks: forest,
            }
        } else {
            Command::DuplicateBlock { id }
        };
        self.execute(command);
        self.blocks()
            .iter()
            .find(|block| !existing.contains(&block.id))
            .map(|block| block.id)
    }
    pub fn copy_block_forest(&self, id: BlockId) -> Option<Vec<Block>> {
        let source = self.blocks().to_vec();
        source.iter().find(|block| block.id == id)?;
        let mut subtree = HashSet::from([id]);
        loop {
            let descendants = source
                .iter()
                .filter(|block| block.parent.is_some_and(|parent| subtree.contains(&parent)))
                .map(|block| block.id)
                .filter(|block| !subtree.contains(block))
                .collect::<Vec<_>>();
            if descendants.is_empty() {
                break;
            }
            subtree.extend(descendants);
        }
        Some(
            source
                .into_iter()
                .filter(|block| subtree.contains(&block.id))
                .collect(),
        )
    }
    pub fn paste_block_forest(
        &mut self,
        anchor: BlockId,
        source: &[Block],
    ) -> Option<(BlockId, BlockKind)> {
        if self.page.locked || source.is_empty() {
            return None;
        }
        let mut blocks = source.to_vec();
        let root = blocks.iter_mut().find(|block| block.parent.is_none())?;
        let focus_kind = if root.kind == BlockKind::Page {
            BlockKind::Paragraph
        } else {
            root.kind
        };
        match root.kind {
            BlockKind::Page => {
                root.kind = BlockKind::Paragraph;
                root.page_ref = None;
                root.folded = false;
                blocks.retain(|block| block.parent.is_none());
                blocks.truncate(1);
            }
            BlockKind::Database | BlockKind::TableCell | BlockKind::Column => return None,
            _ => {}
        }
        let existing = self
            .blocks()
            .iter()
            .map(|block| block.id)
            .collect::<HashSet<_>>();
        self.execute(Command::InsertForest {
            anchor: Some(anchor),
            blocks,
        });
        self.blocks()
            .iter()
            .find(|block| !existing.contains(&block.id))
            .map(|block| (block.id, focus_kind))
    }
    pub fn paste_block_structure(
        &mut self,
        anchor: BlockId,
        parsed: &[quire_core::services::import_service::ParsedBlock],
    ) -> Option<Vec<BlockId>> {
        if self.page.locked || !self.editable(anchor) || parsed.is_empty() {
            return None;
        }
        self.end_typing();
        let current_empty = self.document.block(anchor).is_some_and(|block| {
            block.parent.is_none() && block.kind == BlockKind::Paragraph && block.text.is_empty()
        });
        let blocks = parsed
            .iter()
            .map(|parsed| Block {
                id: self.document.alloc_block_id(),
                page: self.page.id,
                parent: None,
                order: OrderKey::FIRST,
                kind: parsed.kind,
                text: parsed.text.clone(),
                checked: parsed.checked,
                marks: parsed.marks.clone(),
                color: ColorKind::Default,
                background: ColorKind::Default,
                page_ref: None,
                folded: false,
                attachment: None,
                img_percent: 100,
                columns: 0,
                lang: parsed.lang,
                db_ref: None,
                sync_ref: None,
            })
            .collect::<Vec<_>>();
        let mut commands = vec![Command::InsertForest {
            anchor: Some(anchor),
            blocks,
        }];
        if current_empty {
            commands.push(Command::DeleteBlock { id: anchor });
        }
        let changes = command::exec_all(
            &mut self.document,
            &mut self.history,
            self.page.id,
            commands,
        )?;
        let inserted = changes
            .iter()
            .filter_map(|change| match change {
                Change::BlockInserted(block) if block.page == self.page.id => Some(block.id),
                _ => None,
            })
            .collect::<Vec<_>>();
        if inserted.len() != parsed.len() {
            return None;
        }
        self.persistence.record(changes);
        Some(inserted)
    }
    pub fn set_page_title(&mut self, title: String) {
        if self.page.locked || self.page.title == title {
            return;
        }
        let id = self.page.id;
        self.page.title = title.clone();
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == id) {
            page.title = title.clone();
        }
        self.persistence
            .record(vec![Change::PageTitleSet { id, title }]);
    }
    /// Rename any page by id, for the outline's inline title editing. The
    /// current page's title input is kept in step when it is the one renamed;
    /// locked and template pages are refused.
    pub fn set_page_title_by_id(&mut self, id: PageId, title: String) -> bool {
        let Some(index) = self
            .pages
            .iter()
            .position(|page| page.id == id && !page.template)
        else {
            return false;
        };
        if self.pages[index].locked || self.pages[index].title == title {
            return false;
        }
        self.pages[index].title = title.clone();
        if self.page.id == id {
            self.page.title = title.clone();
        }
        self.persistence
            .record(vec![Change::PageTitleSet { id, title }]);
        true
    }
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.settings.get(key).map(String::as_str)
    }
    pub fn mark_home_area(&self) {
        self.persistence.record(vec![Change::MetaSet {
            key: "current-area".into(),
            value: "organizer".into(),
        }]);
    }
    pub fn mark_document_area(&self) {
        self.persistence.record(vec![
            Change::MetaSet {
                key: "current-page".into(),
                value: self.page.id.0.to_string(),
            },
            Change::MetaSet {
                key: "current-area".into(),
                value: "docs".into(),
            },
        ]);
    }
    pub fn recent_pages(&self) -> Vec<PageId> {
        self.setting("gpui.recent-pages")
            .unwrap_or_default()
            .split(',')
            .filter_map(|id| id.parse::<u64>().ok().map(PageId))
            .filter(|id| {
                self.pages
                    .iter()
                    .any(|page| page.id == *id && !page.template)
            })
            .take(8)
            .collect()
    }
    pub fn visit_page(&mut self, id: PageId) {
        if !self
            .pages
            .iter()
            .any(|page| page.id == id && !page.template)
        {
            return;
        }
        let mut recent = self
            .recent_pages()
            .into_iter()
            .filter(|page_id| *page_id != id)
            .collect::<Vec<_>>();
        recent.insert(0, id);
        recent.truncate(8);
        self.set_setting(
            "gpui.recent-pages",
            recent
                .iter()
                .map(|page_id| page_id.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    pub fn set_setting(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        self.settings.insert(key.clone(), value.clone());
        self.persistence
            .record(vec![Change::SettingSet { key, value }]);
    }
    pub fn sync_self_info(&mut self) -> quire_core::services::sync::engine::DeviceInfo {
        use quire_core::services::sync::{SYNC_PORT, engine::DeviceInfo};
        let mut id = self
            .setting("sync.device-id")
            .unwrap_or_default()
            .to_owned();
        if id.is_empty() {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default();
            id = format!("{}-{nonce:x}-{:x}", DeviceInfo::kind(), std::process::id());
            self.set_setting("sync.device-id", id.clone());
        }
        let mut name = self
            .setting("sync.device-name")
            .unwrap_or_default()
            .to_owned();
        if name.is_empty() {
            name = DeviceInfo::default_name(&id);
            self.set_setting("sync.device-name", name.clone());
        }
        DeviceInfo {
            id,
            name,
            kind: DeviceInfo::kind(),
            port: SYNC_PORT,
        }
    }

    pub fn sync_peers(&self) -> Vec<quire_core::services::sync::engine::PeerRecord> {
        let peers = self
            .setting("sync.peers")
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_default();
        // A book can carry this machine's own id (a QR read from itself, an
        // imported settings row, an older build that paired before the
        // listener compared ids). Dialling it merges the workspace with
        // itself, and its ApplyRemote refreshes last_seen, so the self-loop
        // feeds itself once a minute forever. Every read of the book goes
        // through this filter; the row on disk disappears on the next save.
        let self_id = self.setting("sync.device-id").unwrap_or_default();
        quire_core::services::sync::engine::drop_self(peers, self_id)
    }

    /// The book after this device's own row and the dead rows are gone — the
    /// startup repair. Reads the raw setting, because [`sync_peers`] already
    /// filters the self row and a save is only needed when the stored list
    /// itself actually shrinks.
    pub fn sync_repair_book(&mut self, self_id: &str) {
        let raw: Vec<quire_core::services::sync::engine::PeerRecord> = match self
            .setting("sync.peers")
            .and_then(|value| serde_json::from_str(value).ok())
        {
            Some(peers) => peers,
            None => return,
        };
        let raw_len = raw.len();
        let now = quire_core::services::sync::engine::now_unix();
        let kept = sync_compact_book(quire_core::services::sync::engine::prune_peers(
            quire_core::services::sync::engine::drop_self(raw, self_id),
            now,
        ));
        if kept.len() != raw_len {
            self.sync_peers_save(kept);
        }
    }

    /// Replace the whole book — the prune's write path (the pump drops dead
    /// rows; this is how the shorter list gets persisted).
    pub fn sync_peers_save(&mut self, peers: Vec<quire_core::services::sync::engine::PeerRecord>) {
        let peers = sync_compact_book(peers);
        self.set_setting(
            "sync.peers",
            serde_json::to_string(&peers).unwrap_or_default(),
        );
    }

    /// A sighting (or pairing, or rename) of a device on the LAN. `paired`
    /// follows the engine's discovery rule: `Some(true)` for a repeated LAN
    /// announcement (ADR-0029), `None` to keep whatever the row has earned,
    /// `Some(false)` for a stranger that arrived by hello — it becomes a
    /// peer on its first successful round (`sync_mark_done`) and otherwise
    /// ages out on the engine's unpaired TTL.
    pub fn sync_note_device(
        &mut self,
        id: &str,
        name: &str,
        kind: &str,
        ip: &str,
        port: u16,
        paired: Option<bool>,
    ) {
        // This device is not a peer. The discovery listener already drops its
        // own beat, but a hello, a pair request or a QR read can still arrive
        // carrying our id; recording it is exactly how the self-loop starts.
        let self_id = self.setting("sync.device-id").unwrap_or_default();
        if !self_id.is_empty() && id == self_id {
            return;
        }
        let now = quire_core::services::sync::engine::now_unix();
        let mut peers = self.sync_peers();
        if let Some(peer) = peers.iter_mut().find(|peer| peer.id == id) {
            peer.name = name.to_owned();
            peer.kind = kind.to_owned();
            peer.ip = ip.to_owned();
            if port != 0 {
                peer.port = port;
            }
            if let Some(paired) = paired {
                peer.paired = paired;
            }
            peer.last_seen = now;
        } else {
            peers.push(quire_core::services::sync::engine::PeerRecord {
                id: id.to_owned(),
                name: name.to_owned(),
                kind: kind.to_owned(),
                ip: ip.to_owned(),
                port: if port == 0 {
                    quire_core::services::sync::SYNC_PORT
                } else {
                    port
                },
                paired: paired.unwrap_or(true),
                last_seen: now,
                last_sync: String::new(),
            });
        }
        self.set_setting(
            "sync.peers",
            serde_json::to_string(&peers).unwrap_or_default(),
        );
    }

    pub fn sync_mark_done(&mut self, peer_id: &str, ok: bool, message: &str) {
        let mut peers = self.sync_peers();
        let name = if let Some(peer) = peers.iter_mut().find(|peer| peer.id == peer_id) {
            if ok {
                peer.last_sync = quire_core::services::sync::engine::now_rfc3339();
                // The promotion path for a hello-only stranger: one successful
                // round against the card it carried is the whole handshake
                // this protocol has, so that is when the row becomes a peer.
                peer.paired = true;
            }
            peer.name.clone()
        } else {
            peer_id.to_owned()
        };
        self.set_setting(
            "sync.peers",
            serde_json::to_string(&peers).unwrap_or_default(),
        );
        self.sync_log_push(&name, ok, message);
    }

    pub fn sync_log(&self) -> Vec<quire_core::services::sync::engine::LogLine> {
        self.setting("sync.log")
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_default()
    }

    pub fn sync_log_push(&mut self, peer: &str, ok: bool, message: &str) {
        let mut log = self.sync_log();
        log.push(quire_core::services::sync::engine::LogLine {
            at: quire_core::services::sync::engine::now_rfc3339(),
            peer: peer.to_owned(),
            ok,
            message: message.to_owned(),
        });
        if log.len() > 50 {
            log.drain(..log.len() - 50);
        }
        self.set_setting("sync.log", serde_json::to_string(&log).unwrap_or_default());
    }

    pub fn sync_forget_peer(&mut self, id: &str) {
        let mut peers = self.sync_peers();
        peers.retain(|peer| peer.id != id);
        self.set_setting(
            "sync.peers",
            serde_json::to_string(&peers).unwrap_or_default(),
        );
    }

    /// Whether automatic sync is on — the 实时/仅手动 mode switch. The
    /// interval this used to return is retired: the tick pushes on the
    /// write-kick and reconciles on its own sixty-second clock, and a stored
    /// `sync.interval` row from an older build is simply no longer read.
    pub fn sync_auto(&self) -> bool {
        self.setting("sync.auto")
            .map(|value| value != "0")
            .unwrap_or(true)
    }

    /// A failed automatic attempt: the peer rests for sixty seconds before the
    /// tick dials it again. A manual round never checks this map — the press
    /// is the user's will.
    pub fn sync_retry(&mut self, peer_id: &str) {
        self.sync_retry_after.insert(
            peer_id.to_string(),
            quire_core::services::sync::engine::now_unix() + 60,
        );
    }

    /// The attempt succeeded; the peer is immediately eligible again.
    pub fn sync_retry_clear(&mut self, peer_id: &str) {
        self.sync_retry_after.remove(peer_id);
    }

    /// Whether `peer_id` is inside its failure cooldown at unix second `now`.
    pub fn sync_retry_cooling(&self, peer_id: &str, now: u64) -> bool {
        self.sync_retry_after
            .get(peer_id)
            .is_some_and(|until| now < *until)
    }

    pub fn sync_config(&self) -> (bool, u64) {
        let automatic = self
            .setting("sync.auto")
            .map(|value| value != "0")
            .unwrap_or(true);
        let interval = self
            .setting("sync.interval")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(10)
            .max(10);
        (automatic, interval)
    }

    pub fn sync_set_auto(&mut self, automatic: bool) {
        self.set_setting("sync.auto", if automatic { "1" } else { "0" });
    }

    pub fn sync_set_interval(&mut self, seconds: u64) {
        self.set_setting("sync.interval", seconds.max(10).to_string());
    }

    pub fn sync_set_device_name(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.setting("sync.device-name") == Some(name) {
            return false;
        }
        self.set_setting("sync.device-name", name);
        true
    }

    pub fn sync_retire_offline_peers(
        &mut self,
        online_window_secs: u64,
    ) -> Vec<quire_core::services::sync::engine::PeerRecord> {
        let now = quire_core::services::sync::engine::now_unix();
        let mut peers = self.sync_peers();
        let mut retired = Vec::new();
        peers.retain(|peer| {
            if now.saturating_sub(peer.last_seen) >= online_window_secs {
                retired.push(peer.clone());
                false
            } else {
                true
            }
        });
        if !retired.is_empty() {
            self.set_setting(
                "sync.peers",
                serde_json::to_string(&peers).unwrap_or_default(),
            );
        }
        retired
    }

    pub fn sync_prune_stale_peers(
        &mut self,
        stale_after_secs: u64,
    ) -> Vec<quire_core::services::sync::engine::PeerRecord> {
        let now = quire_core::services::sync::engine::now_unix();
        let mut peers = self.sync_peers();
        let mut stale = Vec::new();
        peers.retain(|peer| {
            if now.saturating_sub(peer.last_seen) >= stale_after_secs {
                stale.push(peer.clone());
                false
            } else {
                true
            }
        });
        if !stale.is_empty() {
            self.set_setting(
                "sync.peers",
                serde_json::to_string(&peers).unwrap_or_default(),
            );
        }
        stale
    }

    pub fn sync_log_clear(&mut self) {
        self.set_setting("sync.log", "[]");
    }

    /// Build a complete network-sync snapshot from this session. A partial
    /// database/attachment read is an error: peers interpret omitted rows as
    /// deletions, so returning a shortened snapshot would corrupt the merge.
    pub fn sync_export(
        &mut self,
    ) -> anyhow::Result<quire_core::services::sync::model::SyncSnapshot> {
        use quire_core::{
            core::database::{CellValue, DatabaseId, PropertyId, PropertyKind},
            services::sync::model::{
                self, SAttachment, SBlock, SBoard, SBoardEdge, SBoardNode, SNote, SPage, SRecord,
                STask, STaskList, SValue, SyncSnapshot,
            },
        };
        let me = self.sync_self_info();
        self.persistence.force_flush()?;
        let mut snapshot = SyncSnapshot::default();
        snapshot.device_id = me.id;
        snapshot.device = me.name;
        let shared_pages = self
            .pages
            .iter()
            .filter(|page| !page.template)
            .collect::<Vec<_>>();
        let shared_page_ids = shared_pages
            .iter()
            .map(|page| page.id)
            .collect::<HashSet<_>>();
        snapshot.pages = shared_pages.into_iter().map(SPage::from).collect();
        let shared_blocks = self
            .document
            .all_blocks()
            .filter(|block| shared_page_ids.contains(&block.page))
            .collect::<Vec<_>>();
        let mut shared_attachments = shared_blocks
            .iter()
            .filter_map(|block| block.attachment)
            .chain(
                self.pages
                    .iter()
                    .filter(|page| !page.template)
                    .filter_map(|page| page.cover),
            )
            .collect::<HashSet<_>>();
        snapshot.blocks = shared_blocks.into_iter().map(SBlock::from).collect();
        for board in self
            .boards
            .boards()
            .iter()
            .filter(|board| shared_page_ids.contains(&board.page))
        {
            snapshot.boards.push(SBoard::from(board));
            snapshot
                .board_nodes
                .extend(board.nodes.iter().map(SBoardNode::from));
            snapshot
                .board_edges
                .extend(board.edges.iter().map(SBoardEdge::from));
        }
        snapshot.databases = model::catalog_schema(&self.databases);
        for database in &mut snapshot.databases {
            let records = self.repo.records_of(DatabaseId(database.id))?;
            let record_ids: Vec<_> = records.iter().map(|record| record.id).collect();
            database.records = records
                .iter()
                .map(|record| SRecord {
                    id: record.id.0,
                    db: record.db.0,
                    page: record.page.map(|page| page.0),
                    ord: record.ord.0,
                })
                .collect();
            for property in &database.properties {
                let kind = quire_core::core::database::PropertyKind::try_from_str(&property.kind);
                if kind
                    .map(|kind| kind.is_computed() || kind.is_derived())
                    .unwrap_or(true)
                {
                    continue;
                }
                let values = self.repo.values_of(&record_ids, PropertyId(property.id))?;
                for (record, value) in values {
                    if kind == Some(PropertyKind::Files)
                        && let CellValue::Items(ids) = &value
                    {
                        shared_attachments.extend(ids.iter().filter_map(|id| {
                            id.parse::<u64>()
                                .ok()
                                .map(quire_core::core::types::AttachmentId)
                        }));
                    }
                    database.values.push(SValue::from_core(
                        quire_core::core::database::RecordId(record),
                        PropertyId(property.id),
                        &value,
                    ));
                }
            }
        }
        snapshot.attachments = self
            .attachments
            .values()
            .filter(|attachment| shared_attachments.contains(&attachment.id))
            .map(SAttachment::from)
            .collect();
        snapshot.notes = self.organizer.notes.iter().map(SNote::from).collect();
        snapshot.tasks = self.organizer.tasks.iter().map(STask::from).collect();
        snapshot.lists = self.organizer.lists.iter().map(STaskList::from).collect();
        Ok(snapshot)
    }

    /// Merge a peer's snapshot into the session — three-way, against the
    /// shadow this peer last agreed. The whole write runs under the write-kick's
    /// suppress flag: a merge's rows must not read as a fresh local edit, or
    /// the two sides would push each other's pushes back and forth forever.
    /// `&mut self` makes the clear unconditional, however the body returns.
    /// Rebuild every in-memory structure from what is now in the database.
    ///
    /// The merge's replace_all half writes the file wholesale, and the honest
    /// way for the session to observe it is to load it back — piecemeal
    /// absorption of the same rows is what the old row-by-row path did, and
    /// its blind spots were exactly the UNIQUE. The selected page survives if
    /// the merge kept it; the undo stack does not, because its entries name
    /// rows the merge may have replaced.
    fn reload_in_memory(&mut self) -> anyhow::Result<()> {
        let loaded = self.repo.load()?;
        let board_device = self.boards.device().to_owned();
        let organizer = self.repo.load_organizer()?;
        let databases = self.repo.load_databases()?;
        let attachments = self
            .repo
            .load_attachments()?
            .into_iter()
            .map(|attachment| (attachment.id.as_u64(), attachment))
            .collect::<BTreeMap<_, _>>();
        let next_attachment_id = attachments
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(1);
        let mut document = Document::new(1);
        let mut pages = loaded.pages.clone();
        pages.sort_by_key(|p| p.order);
        for p in &pages {
            document.set_page_blocks(
                p.id,
                loaded
                    .blocks
                    .iter()
                    .filter(|b| b.page == p.id)
                    .cloned()
                    .collect(),
            );
        }
        let previous = self.page.id;
        let page = pages
            .iter()
            .find(|p| p.id == previous)
            .or_else(|| pages.iter().find(|p| !p.template))
            .cloned()
            .unwrap_or_else(|| self.page.clone());
        self.document = document;
        self.pages = pages;
        self.organizer = organizer;
        self.boards = BoardCatalog::from_persisted(loaded.boards.clone());
        self.boards.set_device(&board_device);
        self.databases = databases;
        self.attachments = attachments;
        self.next_attachment_id = next_attachment_id;
        self.page = page;
        self.history = History::default();
        self.typing = None;
        self.organizer_batch = None;
        self.pending_organizer_delete = None;
        Ok(())
    }

    /// Merge a peer's snapshot into the session — three-way, against the
    /// shadow this peer last agreed. The whole write lands quiet: the merge's
    /// rows must not read as a fresh local edit, or the two sides would push
    /// each other's pushes back and forth forever.
    pub fn sync_apply_remote(
        &mut self,
        remote: &quire_core::services::sync::model::SyncSnapshot,
        bytes: &[(u64, Vec<u8>)],
        peer: &quire_core::services::sync::engine::PeerRecord,
    ) -> anyhow::Result<quire_core::services::sync::model::SyncSnapshot> {
        use quire_core::{
            core::{persistence::Change, types::AttachmentId},
            services::sync::model::SyncSnapshot,
        };
        let local = self.sync_export()?;
        let shadow = self
            .setting(&format!("sync.shadow.{}", peer.id))
            .and_then(|value| SyncSnapshot::from_json(value).ok());

        // This shell's export drops the template pages and `replace_all` chains
        // the local seeds back on; the phone's export sends its own five seeds
        // with every snapshot. Merging them would take rows this library keeps
        // out of the merge entirely — under ids the local seeds already hold —
        // and the bulk write would fail on `UNIQUE constraint failed: pages.id`
        // every round, for good. Templates are each device's own seed; drop
        // them, the blocks that ride on them and any parent pointing at one.
        let mut remote = remote.clone();
        let template_ids: std::collections::HashSet<u64> = remote
            .pages
            .iter()
            .filter(|page| page.template)
            .map(|page| page.id)
            .collect();
        if !template_ids.is_empty() {
            remote.pages.retain(|page| !page.template);
            remote
                .blocks
                .retain(|block| !template_ids.contains(&block.page));
            for page in &mut remote.pages {
                if page
                    .parent
                    .is_some_and(|parent| template_ids.contains(&parent))
                {
                    page.parent = None;
                }
            }
        }

        // ── the empty-snapshot gate ──────────────────────────────────────────
        //
        // A snapshot with nothing in it is the ordinary shape of a device that
        // was installed five minutes ago or one whose store was reset. It is
        // **not** a statement that the user deleted everything, and a merge
        // reads absence as a deletion — without this the first round with a
        // fresh peer empties the library that answered it. Local emptiness is
        // not a reason to refuse: that is the ordinary first sync, where the
        // peer is the one with the library and this device is the newcomer.
        let remote_rows = remote.pages.len()
            + remote.blocks.len()
            + remote.notes.len()
            + remote.tasks.len()
            + remote.lists.len();
        let local_rows = local.pages.len()
            + local.blocks.len()
            + local.notes.len()
            + local.tasks.len()
            + local.lists.len();
        if remote_rows == 0 && local_rows > 0 {
            return Err(anyhow::anyhow!(
                "{} 发来的是一份空快照（本机有 {local_rows} 项）—— 已拒绝，这一轮没有动本机的任何数据",
                if remote.device.is_empty() {
                    peer.name.as_str()
                } else {
                    remote.device.as_str()
                }
            ));
        }

        macro_rules! allocator {
            ($name:ident, $last:expr) => {
                let mut $name = $last.saturating_add(1).max(1);
                let mut $name = || {
                    let id = $name;
                    $name = $name.saturating_add(1);
                    id
                };
            };
        }
        // A row the merge renames draws from these allocators, but every other
        // remote row arrives under the id it already carries. Seeding only from
        // this library therefore lets a renamed row take an id the remote still
        // uses, and one id reaches storage twice — `UNIQUE constraint failed:
        // blocks.id`. Both sides' maxima are the floor.
        let floor = |local: u64, remote: u64| local.max(remote);
        allocator!(
            next_page,
            floor(
                self.pages.iter().map(|row| row.id.0).max().unwrap_or(0),
                remote.pages.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        allocator!(
            next_block,
            floor(
                self.document
                    .all_blocks()
                    .map(|row| row.id.0)
                    .max()
                    .unwrap_or(0),
                remote.blocks.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        allocator!(
            next_attachment,
            floor(
                local
                    .attachments
                    .iter()
                    .map(|row| row.id)
                    .max()
                    .unwrap_or(0),
                remote
                    .attachments
                    .iter()
                    .map(|row| row.id)
                    .max()
                    .unwrap_or(0)
            )
        );
        allocator!(
            next_db,
            floor(
                local.databases.iter().map(|row| row.id).max().unwrap_or(0),
                remote.databases.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        allocator!(
            next_property,
            floor(
                local
                    .databases
                    .iter()
                    .flat_map(|db| db.properties.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0),
                remote
                    .databases
                    .iter()
                    .flat_map(|db| db.properties.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0)
            )
        );
        allocator!(
            next_record,
            floor(
                local
                    .databases
                    .iter()
                    .flat_map(|db| db.records.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0),
                remote
                    .databases
                    .iter()
                    .flat_map(|db| db.records.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0)
            )
        );
        allocator!(
            next_view,
            floor(
                local
                    .databases
                    .iter()
                    .flat_map(|db| db.views.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0),
                remote
                    .databases
                    .iter()
                    .flat_map(|db| db.views.iter().map(|row| row.id))
                    .max()
                    .unwrap_or(0)
            )
        );
        allocator!(
            next_note,
            floor(
                local.notes.iter().map(|row| row.id).max().unwrap_or(0),
                remote.notes.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        allocator!(
            next_task,
            floor(
                local.tasks.iter().map(|row| row.id).max().unwrap_or(0),
                remote.tasks.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        allocator!(
            next_list,
            floor(
                local.lists.iter().map(|row| row.id).max().unwrap_or(0),
                remote.lists.iter().map(|row| row.id).max().unwrap_or(0)
            )
        );
        let mut uuid = || quire_core::core::organizer::new_uuid();
        let mut ctx = quire_core::services::sync::merge::MergeCtx {
            next_page: &mut next_page,
            next_block: &mut next_block,
            next_attachment: &mut next_attachment,
            next_db: &mut next_db,
            next_property: &mut next_property,
            next_record: &mut next_record,
            next_view: &mut next_view,
            next_note: &mut next_note,
            next_task: &mut next_task,
            next_list: &mut next_list,
            new_uuid: &mut uuid,
        };
        let outcome = quire_core::services::sync::merge::merge(
            &local,
            shadow.as_ref(),
            &remote,
            &peer.name,
            &mut ctx,
        );
        let attachment_remap = outcome.attachment_remap;
        let mut merged = outcome.merged;
        drop(ctx);

        // Never apply an invalid page/block forest. Network snapshots are
        // untrusted; missing parents and cycles are repaired to the root before
        // the storage tree or in-memory document can be touched.
        normalize_page_tree(&mut merged.pages);
        normalize_block_tree(&mut merged.blocks);
        // A block whose page the merge dropped goes with it, exactly as
        // `ON DELETE CASCADE` would have. The two collections merge on their own,
        // so a page the shadow reads as "deleted here" can drop while a block
        // minted on the peer after the last agreement is still taken; the orphan
        // then fails the bulk write at commit (FOREIGN KEY), leaving the session
        // unable to persist anything at all.
        let surviving_pages: std::collections::BTreeSet<u64> =
            merged.pages.iter().map(|page| page.id).collect();
        merged
            .blocks
            .retain(|block| surviving_pages.contains(&block.page));

        let bytes: std::collections::HashMap<u64, &[u8]> = bytes
            .iter()
            .map(|(id, data)| {
                let target = attachment_remap
                    .iter()
                    .find(|(remote_id, _)| remote_id == id)
                    .map(|(_, local_id)| *local_id)
                    .unwrap_or(*id);
                (target, data.as_slice())
            })
            .collect();
        let mut changes = Vec::<Change>::new();

        // Attachments are materialized before rows point to them. A missing
        // payload fails the round instead of silently persisting a broken file.
        for row in &merged.attachments {
            if self.attachments.contains_key(&row.id) {
                continue;
            }
            let data = bytes
                .get(&row.id)
                .ok_or_else(|| anyhow::anyhow!("对端快照缺少附件 {} 的文件", row.id))?;
            let id = AttachmentId(row.id);
            let stored = if row.mime.starts_with("image/") {
                self.attachment_store.import_bytes(id, &row.name, data).ok()
            } else {
                let temp = std::env::temp_dir().join(format!(
                    "quire-sync-{}-{}-{}.bin",
                    std::process::id(),
                    row.id,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|value| value.as_nanos())
                        .unwrap_or_default()
                ));
                std::fs::write(&temp, data)?;
                let imported = self.attachment_store.import_any_file(id, &temp).ok();
                let _ = std::fs::remove_file(&temp);
                imported
            }
            .ok_or_else(|| anyhow::anyhow!("无法写入同步附件 {}", row.id))?;
            self.attachments.insert(row.id, stored.clone());
            changes.push(Change::AttachmentAdded(stored));
        }

        sync_database_changes(&local.databases, &merged.databases, &mut changes);
        sync_organizer_changes(&local, &merged, &mut changes);

        // ── the document half, as one `PersistedState` ───────────────────────
        //
        // `replace_all` rewrites the pages and blocks tables wholesale. The
        // merge's output is the *agreement*; writing it row by row reads
        // "INSERT" against rows this store already holds but the in-memory
        // view does not know about — a trashed page, a template row, a page
        // another shell deleted — and one such collision is a UNIQUE whose
        // failed batch stays at the head of the flush queue, poisoning every
        // write this session makes afterwards. meta and settings are read out
        // first and handed straight back: the peers table, this device's
        // identity and the per-peer shadows live in them.
        self.persistence
            .force_flush()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let mut base = self
            .repo
            .load()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        // Templates never travel: the export filters them, and the seed is
        // each device's own. The merge's pages therefore cannot see them —
        // chaining the local ones back keeps the replace from wiping rows the
        // snapshot never described.
        let template_pages: Vec<_> = base
            .pages
            .iter()
            .filter(|page| page.template)
            .cloned()
            .collect();
        base.pages = merged
            .pages
            .iter()
            .map(|page| page.to_core())
            .chain(template_pages)
            .collect();
        base.blocks = merged.blocks.iter().map(|block| block.to_core()).collect();
        base.boards = merged.board_rows();
        self.repo
            .replace_all(&base)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;

        // The organizer, the databases and the attachment rows are not part of
        // the document replace. Their diffs are exact — same id, same content
        // skips — so a row the store already holds is an update, never a
        // colliding INSERT.
        if !changes.is_empty() {
            self.repo
                .apply(&changes)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        }

        // Rebuild every in-memory structure from what is now in the file: the
        // merge may have replaced rows the old in-memory view described, and
        // the undo stack names rows that may no longer exist.
        self.reload_in_memory()?;
        self.ensure_page_has_block();
        let me = self.sync_self_info();
        merged.device_id = me.id;
        merged.device = me.name;
        self.set_setting(format!("sync.shadow.{}", peer.id), merged.to_json());
        self.persistence.force_flush()?;
        Ok(merged)
    }

    /// Carry one whole Quire library into this one.
    ///
    /// The rows arrive through `sync_apply_remote` with no shadow, which is the
    /// merge the LAN sync already runs: rows only the other file has arrive,
    /// rows only this file has stay untouched, and a row both sides claim under
    /// one id keeps this side's copy. Writing the import on top of that engine
    /// is what keeps `block_children`, the FTS rows, the organizer uuids and the
    /// attachment pointers correct without a second implementation of them.
    ///
    /// The source is opened as a real session, so it takes its own instance
    /// lock and rotates its own snapshots — a caller that must leave the
    /// original file alone points `source` at a copy.
    pub fn import_library(&mut self, source: &Path) -> Result<ImportReport> {
        use quire_core::{core::types::AttachmentId, services::sync::engine::PeerRecord};
        let source = std::path::absolute(source)?;
        if source == std::path::absolute(&self.path)? {
            bail!("导入源就是当前库，无需导入");
        }
        if !source.is_file() {
            bail!("导入源不存在：{}", source.display());
        }
        let mut from =
            Session::open(&source).with_context(|| format!("无法打开导入源：{source:?}"))?;
        let remote = from.sync_export()?;
        if remote.pages.is_empty() {
            bail!(
                "导入源没有可导入的页面：{}",
                from.path.display().to_string()
            );
        }
        let mut bytes: Vec<(u64, Vec<u8>)> = Vec::new();
        for attachment in &remote.attachments {
            let id = AttachmentId(attachment.id);
            let path = from
                .attachment_display_path(id)
                .or_else(|| from.attachment_path(id));
            match path.as_ref().and_then(|path| std::fs::read(path).ok()) {
                Some(blob) => bytes.push((attachment.id, blob)),
                None => bail!(
                    "导入源缺少附件 {}（{}），导入中止",
                    attachment.id,
                    from.path.display()
                ),
            }
        }
        let peer = PeerRecord {
            id: "library-import".to_owned(),
            name: "导入的 Quire 库".to_owned(),
            kind: "desktop".to_owned(),
            ip: "127.0.0.1".to_owned(),
            port: 0,
            paired: true,
            last_seen: 0,
            last_sync: String::new(),
        };
        let before = Counts::of(self);
        let local_pages = self
            .pages
            .iter()
            .map(|page| page.id)
            .collect::<std::collections::BTreeSet<_>>();
        drop(from);
        self.sync_apply_remote(&remote, &bytes, &peer)?;
        let after = Counts::of(self);
        let report = ImportReport {
            source,
            pages_before: before.pages,
            pages_after: after.pages,
            blocks_before: before.blocks,
            blocks_after: after.blocks,
            notes_before: before.notes,
            notes_after: after.notes,
            tasks_before: before.tasks,
            tasks_after: after.tasks,
            attachments_before: before.attachments,
            attachments_after: after.attachments,
            imported_pages: self
                .pages
                .iter()
                .filter(|page| !page.template && !local_pages.contains(&page.id))
                .map(|page| page.title.clone())
                .collect(),
        };
        Ok(report)
    }

    pub fn set_page_layout(&mut self, full_width: bool, small_text: bool) {
        if self.page.locked
            || (self.page.full_width == full_width && self.page.small_text == small_text)
        {
            return;
        }
        self.page.full_width = full_width;
        self.page.small_text = small_text;
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == self.page.id) {
            page.full_width = full_width;
            page.small_text = small_text;
        }
        self.persistence.record(vec![Change::PageLayoutSet {
            id: self.page.id,
            full_width,
            small_text,
        }]);
    }
    pub fn set_page_font(&mut self, font: PageFont) {
        if self.page.locked || self.page.font == font {
            return;
        }
        self.page.font = font;
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == self.page.id) {
            page.font = font;
        }
        self.persistence.record(vec![Change::PageFontSet {
            id: self.page.id,
            font,
        }]);
    }
    pub fn set_page_locked(&mut self, locked: bool) {
        if self.page.locked == locked {
            return;
        }
        self.page.locked = locked;
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == self.page.id) {
            page.locked = locked;
        }
        self.persistence.record(vec![Change::PageLockedSet {
            id: self.page.id,
            locked,
        }]);
    }

    // ─── shared page boards ────────────────────────────────────────────────
    //
    // The catalog carries the invariants and revisions; this is only the one
    // writer funnel. Every successful mutation records the catalog's exact
    // changes, so a board write goes through the same persistence queue as the
    // document and the organizer.

    pub fn board_delete(&mut self, board: &str) -> bool {
        let Some(changes) = self.boards.delete_board(board) else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_add_node(
        &mut self,
        board: &str,
        page: PageId,
        shape: quire_core::core::board::BoardShape,
    ) -> bool {
        if !self
            .pages
            .iter()
            .any(|candidate| candidate.id == page && !candidate.template)
        {
            return false;
        }
        let Some(changes) = self
            .boards
            .add_node(board, page, shape, None, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    /// Add a node that is only a card in the graph: it gets its own label and
    /// a synthetic page key, and no row is created in `pages`. Returns that
    /// key so the shell can select the new node.
    pub fn board_add_free_node(
        &mut self,
        board: &str,
        label: String,
        shape: quire_core::core::board::BoardShape,
    ) -> Option<PageId> {
        self.board_add_free_node_at(board, label, shape, None)
    }

    /// Same as `board_add_free_node`, with an explicit grid slot for the
    /// shell's "create where I clicked / next to the selected node". The core
    /// still owns the slot invariant and returns `None` on a collision.
    pub fn board_add_free_node_at(
        &mut self,
        board: &str,
        label: String,
        shape: quire_core::core::board::BoardShape,
        position: Option<(u32, u32)>,
    ) -> Option<PageId> {
        let changes =
            self.boards
                .add_free_node(board, &label, shape, position, board_now_millis())?;
        let key = match changes.as_slice() {
            [quire_core::core::persistence::Change::BoardNodeSet(node)] => node.page,
            _ => return None,
        };
        self.persistence.record(changes);
        Some(key)
    }

    /// Edit a free node's own label. Only a label-bearing node is accepted;
    /// a page-linked node must use `board_set_node_page` / page rename, so
    /// this can never silently detach a page from its node.
    pub fn board_set_free_label(&mut self, board: &str, node: &str, label: &str) -> bool {
        if !self
            .boards
            .node(board, node)
            .is_some_and(|node| !node.label.is_empty())
        {
            return false;
        }
        let Some(changes) = self
            .boards
            .unbind_node(board, node, label, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    /// Detach a node from its page, keeping the node, its edges and its slot;
    /// the page itself is left for the caller to delete or keep.
    pub fn board_unbind_node(&mut self, board: &str, node: &str, label: &str) -> bool {
        let Some(changes) = self
            .boards
            .unbind_node(board, node, label, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    /// Create a new child page under the board's owner and add it as a node,
    /// without leaving the board. One gesture makes both the page and its
    /// graph membership, so a new node is immediately a full page in the
    /// directory, search and page tree.
    pub fn create_board_node_page(
        &mut self,
        board: &str,
        title: String,
        shape: quire_core::core::board::BoardShape,
    ) -> Option<PageId> {
        let owner = self.boards.board(board)?.page;
        if self
            .pages
            .iter()
            .find(|page| page.id == owner)
            .is_none_or(|page| page.locked || page.template)
        {
            return None;
        }
        let title = if title.trim().is_empty() {
            "新节点".to_owned()
        } else {
            title
        };
        let page = self.create_child_page_and_return(owner, title)?;
        if !self.board_add_node(board, page, shape) {
            return None;
        }
        Some(page)
    }

    /// Change which page an existing node points at. The board core keeps the
    /// node UUID, slot, shape and edges; this wrapper only records its row
    /// change through the same persistence queue as every other board write.
    pub fn board_set_node_page(&mut self, board: &str, node: &str, page: PageId) -> bool {
        if !self
            .pages
            .iter()
            .any(|candidate| candidate.id == page && !candidate.template)
        {
            return false;
        }
        let Some(changes) = self
            .boards
            .set_node_page(board, node, page, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_remove_node(&mut self, board: &str, node: &str) -> bool {
        let Some(changes) = self.boards.remove_node(board, node) else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_move_node(&mut self, board: &str, node: &str, col: u32, row: u32) -> bool {
        let Some(changes) = self
            .boards
            .move_node(board, node, col, row, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_set_shape(
        &mut self,
        board: &str,
        node: &str,
        shape: quire_core::core::board::BoardShape,
    ) -> bool {
        let Some(changes) = self
            .boards
            .set_shape(board, node, shape, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_set_edge(
        &mut self,
        board: &str,
        from: &str,
        to: &str,
        dashed: bool,
        arrow: bool,
    ) -> bool {
        let Some(changes) =
            self.boards
                .set_edge(board, from, to, dashed, arrow, board_now_millis())
        else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn board_remove_edge(&mut self, board: &str, edge: &str) -> bool {
        let Some(changes) = self.boards.remove_edge(board, edge) else {
            return false;
        };
        self.persistence.record(changes);
        true
    }

    pub fn set_sync_source(&mut self, id: BlockId, source: Option<BlockId>) -> bool {
        if self.page.locked {
            return false;
        }
        let Some(block) = self.document.block(id) else {
            return false;
        };
        if block.page != self.page.id || block.kind != BlockKind::Synced {
            return false;
        }
        if source
            .is_some_and(|source_id| source_id == id || self.document.block(source_id).is_none())
        {
            return false;
        }
        let previous = block.sync_ref;
        let previous_text = block.text.clone();
        if previous == source {
            return true;
        }
        self.end_typing();
        let mut apply = Vec::new();
        let mut revert = Vec::new();
        if !previous_text.is_empty() {
            apply.push(Change::BlockTextSet {
                id,
                text: String::new(),
            });
            revert.push(Change::BlockTextSet {
                id,
                text: previous_text,
            });
        }
        apply.push(Change::BlockSyncSet { id, source });
        revert.insert(
            0,
            Change::BlockSyncSet {
                id,
                source: previous,
            },
        );
        self.apply_entry(Entry { apply, revert });
        true
    }

    pub fn set_page_reference(&mut self, id: BlockId, target: Option<PageId>) -> bool {
        if self.page.locked {
            return false;
        }
        let Some(block) = self.document.block(id) else {
            return false;
        };
        if block.page != self.page.id || !matches!(block.kind, BlockKind::Page | BlockKind::Link) {
            return false;
        }
        if target.is_some_and(|page_id| {
            !self
                .pages
                .iter()
                .any(|page| page.id == page_id && !page.template)
        }) {
            return false;
        }
        let previous = block.page_ref;
        let previous_text = block.text.clone();
        if previous == target {
            return true;
        }
        self.end_typing();
        let mut apply = Vec::new();
        let mut revert = Vec::new();
        if !previous_text.is_empty() {
            apply.push(Change::BlockTextSet {
                id,
                text: String::new(),
            });
            revert.push(Change::BlockTextSet {
                id,
                text: previous_text,
            });
        }
        apply.push(Change::BlockRefSet { id, page: target });
        revert.insert(0, Change::BlockRefSet { id, page: previous });
        self.apply_entry(Entry { apply, revert });
        true
    }
    pub fn create_note(&mut self) -> NoteId {
        self.create_note_with_content("新建笔记".into(), String::new(), Vec::new())
    }
    pub fn create_note_with_content(
        &mut self,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> NoteId {
        let id = NoteId(
            self.organizer
                .notes
                .iter()
                .map(|note| note.id.0)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(1),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let note = Note {
            id,
            uuid: organizer::new_uuid(),
            title,
            body,
            pinned: false,
            tags,
            created: seconds,
            edited: seconds,
            ref_note: None,
            deleted_at: None,
            rev: organizer::rev(millis, "quire-gpui"),
        };
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::CreateNote { note },
        ) else {
            return id;
        };
        self.apply_organizer_entry(entry);
        id
    }
    pub fn create_note_reply(&mut self, parent: NoteId, body: String) -> Option<NoteId> {
        self.organizer.note(parent)?;
        let id = NoteId(
            self.organizer
                .notes
                .iter()
                .map(|note| note.id.0)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(1),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let note = Note {
            id,
            uuid: organizer::new_uuid(),
            title: String::new(),
            body,
            pinned: false,
            tags: Vec::new(),
            created: seconds,
            edited: seconds,
            ref_note: Some(parent),
            deleted_at: None,
            rev: organizer::rev(millis, "quire-gpui"),
        };
        let entry = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::CreateNote { note },
        )?;
        self.apply_organizer_entry(entry);
        Some(id)
    }
    pub fn update_note_content(&mut self, id: NoteId, title: String, body: String) -> bool {
        let Some(tags) = self.organizer.note(id).map(|note| note.tags.clone()) else {
            return false;
        };
        self.update_note_editor(id, title, body, tags)
    }
    pub fn update_note_editor(
        &mut self,
        id: NoteId,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> bool {
        let Some(before) = self
            .organizer
            .notes
            .iter()
            .find(|note| note.id == id)
            .cloned()
        else {
            return false;
        };
        if before.title == title && before.body == body && before.tags == tags {
            return false;
        }
        let mut after = before.clone();
        after.title = title;
        after.body = body;
        after.tags = tags;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        after.edited = now.as_secs().min(i64::MAX as u64) as i64;
        after.rev = organizer::rev(now.as_millis().min(i64::MAX as u128) as i64, "quire-gpui");
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::UpdateNote { id, before, after },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    pub fn set_note_pinned(&mut self, id: NoteId, pinned: bool) -> bool {
        self.update_note_metadata(id, |note| note.pinned = pinned)
    }
    pub fn set_note_tags(&mut self, id: NoteId, tags: Vec<String>) -> bool {
        self.update_note_metadata(id, |note| note.tags = tags)
    }

    pub fn organizer_tag_suggestions(&self, draft: &str) -> Vec<String> {
        let Some(hash) = draft.rfind('#') else {
            return Vec::new();
        };
        let typed = &draft[hash + 1..];
        if typed.contains([' ', '\n', '\t']) {
            return Vec::new();
        }
        let prefix = typed.to_lowercase();
        let tags: BTreeSet<String> = self
            .organizer
            .live_notes()
            .filter(|note| !self.note_delete_is_pending(note.id))
            .map(|note| &note.tags)
            .chain(
                self.organizer
                    .live_tasks()
                    .filter(|task| !self.task_delete_is_pending(task.id))
                    .map(|task| &task.tags),
            )
            .flat_map(|tags| tags.iter().cloned())
            .collect();
        let mut suggestions = tags
            .into_iter()
            .filter(|tag| {
                if prefix.is_empty() {
                    return true;
                }
                let last = tag.rsplit('/').next().unwrap_or_default();
                tag.to_lowercase().starts_with(&prefix) || last.to_lowercase().starts_with(&prefix)
            })
            .collect::<Vec<_>>();
        suggestions.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        suggestions.truncate(5);
        suggestions
    }
    pub fn set_note_trashed(&mut self, id: NoteId, trashed: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let deleted_at = trashed.then(|| now.as_secs().min(i64::MAX as u64) as i64);
        self.update_note_metadata(id, |note| note.deleted_at = deleted_at)
    }
    pub fn set_notes_trashed(&mut self, ids: &[NoteId], trashed: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let deleted_at = trashed.then(|| now.as_secs().min(i64::MAX as u64) as i64);
        let commands = ids
            .iter()
            .filter_map(|id| {
                let before = self.organizer.note(*id)?.clone();
                let mut after = before.clone();
                after.deleted_at = deleted_at;
                after.rev = organizer::rev(millis, "quire-gpui");
                Some(Command::UpdateNote {
                    id: *id,
                    before,
                    after,
                })
            })
            .collect::<Vec<_>>();
        self.apply_organizer_batch(commands)
    }
    pub fn pending_organizer_delete(&self) -> Option<&PendingOrganizerDelete> {
        self.pending_organizer_delete.as_ref()
    }
    pub fn note_delete_is_pending(&self, id: NoteId) -> bool {
        self.pending_organizer_delete
            .as_ref()
            .is_some_and(|pending| !pending.is_task && pending.ids.contains(&id.0))
    }
    pub fn task_delete_is_pending(&self, id: TaskId) -> bool {
        self.pending_organizer_delete
            .as_ref()
            .is_some_and(|pending| pending.is_task && pending.ids.contains(&id.0))
    }
    pub fn defer_trash_notes(&mut self, ids: &[NoteId], message: String) -> (u64, bool) {
        let committed_previous = self.commit_pending_organizer_delete_if_any();
        self.next_organizer_delete_token = self.next_organizer_delete_token.saturating_add(1);
        let token = self.next_organizer_delete_token;
        self.pending_organizer_delete = Some(PendingOrganizerDelete {
            token,
            ids: ids.iter().map(|id| id.0).collect(),
            is_task: false,
            message,
        });
        (token, committed_previous)
    }
    pub fn defer_trash_tasks(&mut self, ids: &[TaskId], message: String) -> (u64, bool) {
        let committed_previous = self.commit_pending_organizer_delete_if_any();
        self.next_organizer_delete_token = self.next_organizer_delete_token.saturating_add(1);
        let token = self.next_organizer_delete_token;
        self.pending_organizer_delete = Some(PendingOrganizerDelete {
            token,
            ids: ids.iter().map(|id| id.0).collect(),
            is_task: true,
            message,
        });
        (token, committed_previous)
    }
    pub fn undo_pending_organizer_delete(&mut self) -> bool {
        self.pending_organizer_delete.take().is_some()
    }
    pub fn commit_pending_organizer_delete(&mut self, token: u64) -> bool {
        let Some(pending) = self
            .pending_organizer_delete
            .as_ref()
            .filter(|pending| pending.token == token)
            .cloned()
        else {
            return false;
        };
        self.pending_organizer_delete = None;
        if pending.is_task {
            let ids = pending.ids.into_iter().map(TaskId).collect::<Vec<_>>();
            self.set_tasks_trashed(&ids, true)
        } else {
            let ids = pending.ids.into_iter().map(NoteId).collect::<Vec<_>>();
            self.set_notes_trashed(&ids, true)
        }
    }
    fn commit_pending_organizer_delete_if_any(&mut self) -> bool {
        self.pending_organizer_delete
            .as_ref()
            .map(|pending| pending.token)
            .is_some_and(|token| self.commit_pending_organizer_delete(token))
    }
    fn update_note_metadata(&mut self, id: NoteId, update: impl FnOnce(&mut Note)) -> bool {
        let Some(before) = self.organizer.note(id).cloned() else {
            return false;
        };
        let mut after = before.clone();
        update(&mut after);
        if before == after {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        after.rev = organizer::rev(now.as_millis().min(i64::MAX as u128) as i64, "quire-gpui");
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::UpdateNote { id, before, after },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    pub fn create_task(&mut self, title: String) -> TaskId {
        self.create_task_in(ListId::INBOX, title)
    }
    pub fn create_task_in(&mut self, list: ListId, title: String) -> TaskId {
        let id = TaskId(
            self.organizer
                .tasks
                .iter()
                .map(|task| task.id.0)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(1),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let last_order = self.organizer.tasks_in(list).map(|task| task.ord).max();
        let task = Task {
            id,
            uuid: organizer::new_uuid(),
            list,
            title,
            notes: String::new(),
            priority: Priority::None,
            due: None,
            repeat: Repeat::None,
            done: false,
            completed_at: None,
            tags: Vec::new(),
            subtasks: Vec::<Subtask>::new(),
            created: seconds,
            edited: seconds,
            ord: OrderKey::between(last_order, None).unwrap_or(OrderKey(
                last_order.unwrap_or(OrderKey::FIRST).0.saturating_add(1),
            )),
            deleted_at: None,
            rev: organizer::rev(millis, "quire-gpui"),
        };
        if let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::CreateTask { task },
        ) {
            self.apply_organizer_entry(entry);
        }
        id
    }
    /// Convert live notes into Inbox tasks and trash the source notes in one
    /// organizer batch. One Ctrl+Z restores the notes and removes every task
    /// the conversion created; no half-converted selection can be committed.
    /// The order of `ids` is preserved so callers can pass the visible order.
    pub fn convert_notes_to_tasks(&mut self, ids: &[NoteId]) -> Vec<TaskId> {
        if ids.is_empty() {
            return Vec::new();
        }
        self.end_typing();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let rev = organizer::rev(millis, "quire-gpui");
        let mut next_task = self
            .organizer
            .tasks
            .iter()
            .map(|task| task.id.0)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(1);
        let mut previous_order = self
            .organizer
            .tasks_in(ListId::INBOX)
            .map(|task| task.ord)
            .max();
        let mut seen = HashSet::new();
        let mut commands = Vec::new();
        let mut task_ids = Vec::new();
        for note_id in ids.iter().copied().filter(|id| seen.insert(*id)) {
            if self.note_delete_is_pending(note_id) {
                continue;
            }
            let Some(before) = self
                .organizer
                .note(note_id)
                .filter(|note| !note.is_trashed())
                .cloned()
            else {
                continue;
            };
            let task_id = TaskId(next_task);
            next_task = next_task.saturating_add(1);
            let order = OrderKey::between(previous_order, None).unwrap_or(OrderKey(
                previous_order
                    .unwrap_or(OrderKey::FIRST)
                    .0
                    .saturating_add(1),
            ));
            previous_order = Some(order);
            let task = Task {
                id: task_id,
                uuid: organizer::new_uuid(),
                list: ListId::INBOX,
                title: converted_note_task_title(&before),
                notes: before.body.clone(),
                priority: Priority::None,
                due: None,
                repeat: Repeat::None,
                done: false,
                completed_at: None,
                tags: before.tags.clone(),
                subtasks: Vec::<Subtask>::new(),
                created: seconds,
                edited: seconds,
                ord: order,
                deleted_at: None,
                rev: rev.clone(),
            };
            let mut after = before.clone();
            after.deleted_at = Some(seconds);
            after.rev = rev.clone();
            commands.push(Command::CreateTask { task });
            commands.push(Command::UpdateNote {
                id: note_id,
                before,
                after,
            });
            task_ids.push(task_id);
        }
        if commands.is_empty() || !self.apply_organizer_batch(commands) {
            return Vec::new();
        }
        task_ids
    }
    pub fn create_task_list(&mut self, name: String) -> ListId {
        let id = ListId(
            self.organizer
                .lists
                .iter()
                .map(|list| list.id.0)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(1),
        );
        let previous = self.organizer.lists.iter().map(|list| list.ord).max();
        let list = TaskList {
            id,
            name,
            color: ColorKind::ALL[id.0 as usize % ColorKind::ALL.len()],
            ord: OrderKey::between(previous, None).unwrap_or(OrderKey(
                previous.unwrap_or(OrderKey::FIRST).0.saturating_add(1),
            )),
        };
        if let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::CreateTaskList { list },
        ) {
            self.apply_organizer_entry(entry);
        }
        id
    }
    pub fn update_task_list(&mut self, id: ListId, name: String, color: ColorKind) -> bool {
        let Some(before) = self.organizer.list(id).cloned() else {
            return false;
        };
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let mut after = before.clone();
        after.name = name.to_owned();
        after.color = color;
        if before == after {
            return false;
        }
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::UpdateTaskList { id, before, after },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    pub fn set_task_list(&mut self, id: TaskId, list: ListId) -> bool {
        self.update_task(id, |task| task.list = list)
    }
    pub fn delete_task_list(&mut self, id: ListId) -> Option<usize> {
        let list = self.organizer.list(id)?.clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let mut tasks = self.organizer.tasks_in(id).cloned().collect::<Vec<_>>();
        tasks.sort_by_key(|task| task.ord);
        let mut previous = self
            .organizer
            .tasks_in(ListId::INBOX)
            .map(|task| task.ord)
            .max();
        let moved = tasks
            .into_iter()
            .map(|before| {
                let mut after = before.clone();
                after.list = ListId::INBOX;
                after.edited = seconds;
                after.rev = organizer::rev(millis, "quire-gpui");
                after.ord = OrderKey::between(previous, None).unwrap_or(OrderKey(
                    previous.unwrap_or(OrderKey::FIRST).0.saturating_add(1),
                ));
                previous = Some(after.ord);
                (before, after)
            })
            .collect::<Vec<_>>();
        let count = moved.len();
        let entry = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::DeleteTaskList { list, moved },
        )?;
        self.apply_organizer_entry(entry);
        Some(count)
    }
    pub fn update_task_content(&mut self, id: TaskId, title: String, notes: String) -> bool {
        let Some(due) = self.organizer.task(id).and_then(|task| task.due.clone()) else {
            return self.update_task_editor(id, title, notes, None);
        };
        self.update_task_editor(id, title, notes, Some(due))
    }
    pub fn update_task_editor(
        &mut self,
        id: TaskId,
        title: String,
        notes: String,
        due: Option<String>,
    ) -> bool {
        let Some(tags) = self.organizer.task(id).map(|task| task.tags.clone()) else {
            return false;
        };
        self.update_task_editor_tags(id, title, notes, due, tags)
    }
    pub fn update_task_editor_tags(
        &mut self,
        id: TaskId,
        title: String,
        notes: String,
        due: Option<String>,
        tags: Vec<String>,
    ) -> bool {
        if due
            .as_deref()
            .is_some_and(|date| !quire_core::core::date::is_iso_date(date))
        {
            return false;
        }
        self.update_task(id, |task| {
            task.title = title;
            task.notes = notes;
            task.due = due;
            task.tags = tags;
        })
    }
    pub fn set_task_done(&mut self, id: TaskId, done: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .min(i64::MAX as u64) as i64;
        self.update_task(id, |task| {
            task.done = done;
            task.completed_at = done.then_some(now);
        })
    }
    pub fn set_task_priority(&mut self, id: TaskId, priority: Priority) -> bool {
        self.update_task(id, |task| task.priority = priority)
    }
    pub fn set_task_repeat(&mut self, id: TaskId, repeat: organizer::Repeat) -> bool {
        self.update_task(id, |task| task.repeat = repeat)
    }
    pub fn set_task_tags(&mut self, id: TaskId, tags: Vec<String>) -> bool {
        self.update_task(id, |task| task.tags = tags)
    }
    pub fn add_subtask(&mut self, id: TaskId, title: String) -> bool {
        let next_id = self
            .organizer
            .task(id)
            .map(|task| task.subtasks.iter().map(|item| item.id).max().unwrap_or(0) + 1);
        let Some(next_id) = next_id else { return false };
        self.update_task(id, |task| {
            task.subtasks.push(Subtask {
                id: next_id,
                title,
                done: false,
            });
        })
    }
    pub fn set_subtask_done(&mut self, id: TaskId, subtask_id: u64, done: bool) -> bool {
        self.update_task(id, |task| {
            if let Some(subtask) = task.subtasks.iter_mut().find(|item| item.id == subtask_id) {
                subtask.done = done;
            }
        })
    }
    pub fn delete_subtask(&mut self, id: TaskId, subtask_id: u64) -> bool {
        self.update_task(id, |task| {
            task.subtasks.retain(|item| item.id != subtask_id);
        })
    }
    pub fn set_subtask_title(&mut self, id: TaskId, subtask_id: u64, title: String) -> bool {
        self.update_task(id, |task| {
            if let Some(subtask) = task.subtasks.iter_mut().find(|item| item.id == subtask_id) {
                subtask.title = title;
            }
        })
    }
    pub fn set_tasks_done(&mut self, ids: &[TaskId], done: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let commands = ids
            .iter()
            .filter_map(|id| {
                let before = self.organizer.task(*id)?.clone();
                let mut after = before.clone();
                after.done = done;
                after.completed_at = done.then_some(seconds);
                after.edited = seconds;
                after.rev = organizer::rev(millis, "quire-gpui");
                Some(Command::UpdateTask {
                    id: *id,
                    before,
                    after,
                })
            })
            .collect::<Vec<_>>();
        self.apply_organizer_batch(commands)
    }
    pub fn set_tasks_list(&mut self, ids: &[TaskId], list: ListId) -> bool {
        if list != ListId::INBOX && self.organizer.list(list).is_none() {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let mut previous = self.organizer.tasks_in(list).map(|task| task.ord).max();
        let mut seen = std::collections::HashSet::new();
        let commands = ids
            .iter()
            .filter(|id| seen.insert(**id))
            .filter_map(|id| {
                let before = self.organizer.task(*id)?.clone();
                if before.is_trashed() || before.list == list {
                    return None;
                }
                let mut after = before.clone();
                after.list = list;
                after.edited = seconds;
                after.rev = organizer::rev(millis, "quire-gpui");
                after.ord = OrderKey::between(previous, None).unwrap_or(OrderKey(
                    previous.unwrap_or(OrderKey::FIRST).0.saturating_add(1),
                ));
                previous = Some(after.ord);
                Some(Command::UpdateTask {
                    id: *id,
                    before,
                    after,
                })
            })
            .collect::<Vec<_>>();
        self.apply_organizer_batch(commands)
    }
    pub fn set_tasks_trashed(&mut self, ids: &[TaskId], trashed: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let millis = now.as_millis().min(i64::MAX as u128) as i64;
        let seconds = now.as_secs().min(i64::MAX as u64) as i64;
        let commands = ids
            .iter()
            .filter_map(|id| {
                let before = self.organizer.task(*id)?.clone();
                let mut after = before.clone();
                after.deleted_at = trashed.then_some(seconds);
                after.rev = organizer::rev(millis, "quire-gpui");
                Some(Command::UpdateTask {
                    id: *id,
                    before,
                    after,
                })
            })
            .collect::<Vec<_>>();
        self.apply_organizer_batch(commands)
    }
    pub fn purge_organizer_note(&mut self, id: NoteId) -> bool {
        self.commit_pending_organizer_delete_if_any();
        let Some(note) = self
            .organizer
            .note(id)
            .filter(|note| note.is_trashed())
            .cloned()
        else {
            return false;
        };
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::DeleteNote { note },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    pub fn purge_organizer_task(&mut self, id: TaskId) -> bool {
        self.commit_pending_organizer_delete_if_any();
        let Some(task) = self
            .organizer
            .task(id)
            .filter(|task| task.is_trashed())
            .cloned()
        else {
            return false;
        };
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::DeleteTask { task },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    pub fn empty_organizer_bin(&mut self, is_task: bool) -> usize {
        self.commit_pending_organizer_delete_if_any();
        let commands = if is_task {
            self.organizer
                .trashed_tasks()
                .cloned()
                .map(|task| Command::DeleteTask { task })
                .collect()
        } else {
            self.organizer
                .trashed_notes()
                .cloned()
                .map(|note| Command::DeleteNote { note })
                .collect()
        };
        let Some(changes) = command::exec_all(
            &mut self.document,
            &mut self.history,
            ORGANIZER_STACK,
            commands,
        ) else {
            return 0;
        };
        let count = changes
            .iter()
            .filter(|change| {
                matches!(
                    change,
                    Change::NoteDeleted { .. } | Change::TaskDeleted { .. }
                )
            })
            .count();
        self.apply_organizer_changes(&changes);
        self.persistence.record(changes);
        count
    }
    fn apply_organizer_batch(&mut self, commands: Vec<Command>) -> bool {
        let Some(changes) = command::exec_all(
            &mut self.document,
            &mut self.history,
            ORGANIZER_STACK,
            commands,
        ) else {
            return false;
        };
        self.apply_organizer_changes(&changes);
        self.persistence.record(changes);
        true
    }
    pub fn set_task_due(&mut self, id: TaskId, due: Option<String>) -> bool {
        if due
            .as_deref()
            .is_some_and(|date| !quire_core::core::date::is_iso_date(date))
        {
            return false;
        }
        self.update_task(id, |task| task.due = due)
    }
    pub fn set_task_trashed(&mut self, id: TaskId, trashed: bool) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .min(i64::MAX as u64) as i64;
        self.update_task(id, |task| {
            task.deleted_at = trashed.then_some(now);
        })
    }

    /// Apply the organizer's JSON command envelope. Accepted operations go
    /// through the same core-backed session methods as direct edits and are
    /// combined into one undo entry. Errors are reported per operation;
    /// malformed JSON leaves the caller's editor intact.
    pub fn apply_organizer_commands(&mut self, is_task: bool, json: &str) -> Result<String> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let operations = value
            .get("operations")
            .and_then(serde_json::Value::as_array)
            .filter(|ops| !ops.is_empty())
            .context("缺少非空 operations 数组")?;
        debug_assert!(self.organizer_batch.is_none());
        self.organizer_batch = Some(Entry {
            apply: Vec::new(),
            revert: Vec::new(),
        });
        let mut succeeded = 0usize;
        let mut failures = Vec::new();
        for (index, op) in operations.iter().enumerate() {
            match self.apply_organizer_operation(is_task, op) {
                Ok(true) => succeeded += 1,
                Ok(false) => failures.push(format!("第{}项未产生更改", index + 1)),
                Err(reason) => failures.push(format!("第{}项：{reason}", index + 1)),
            }
        }
        if let Some(batch) = self.organizer_batch.take()
            && !batch.apply.is_empty()
        {
            self.history.push(ORGANIZER_STACK, batch);
        }
        let mut result = format!("指令完成：成功 {succeeded} / 失败 {}", failures.len());
        if let Some(first) = failures.first() {
            result.push_str(&format!("（{first}）"));
        }
        Ok(result)
    }

    fn apply_organizer_operation(
        &mut self,
        is_task: bool,
        op: &serde_json::Value,
    ) -> std::result::Result<bool, String> {
        let string = |key: &str| {
            op.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        };
        let tags = || {
            op.get("tags")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let action = string("action").ok_or_else(|| "缺少 action 字段".to_owned())?;
        if is_task && (action == "create" || action == "update" || action == "set_due") {
            let date = string("due_date");
            let clear = op.get("clear_due").and_then(serde_json::Value::as_bool) == Some(true);
            if action == "set_due" && date.is_none() && !clear {
                return Err("set_due 需要 due_date 或 clear_due".to_owned());
            }
            if !clear
                && date
                    .as_deref()
                    .is_some_and(|value| !quire_core::core::date::is_iso_date(value))
            {
                return Err("due_date 必须是 YYYY-MM-DD".to_owned());
            }
        }
        if is_task {
            if let Some(priority) = op.get("priority").and_then(serde_json::Value::as_i64) {
                if !(0..=3).contains(&priority) {
                    return Err("priority 必须是 0–3".to_owned());
                }
            }
            if (action == "move" || action == "update")
                && (op.get("list_id").is_some() || op.get("list_name").is_some())
            {
                let list = if let Some(raw) = op.get("list_id").and_then(serde_json::Value::as_u64)
                {
                    ListId(raw)
                } else {
                    let name =
                        string("list_name").ok_or_else(|| "move 需要 list_name".to_owned())?;
                    if name == "收集箱" {
                        ListId::INBOX
                    } else {
                        self.organizer
                            .lists
                            .iter()
                            .find(|list| list.name == name)
                            .map(|list| list.id)
                            .ok_or_else(|| format!("清单不存在：{name}"))?
                    }
                };
                if !list.is_inbox() && self.organizer.list(list).is_none() {
                    return Err(format!("清单不存在：{}", list.0));
                }
            }
        }
        if !is_task && action == "create" {
            let id = self.create_note_with_content(
                string("title").unwrap_or_default(),
                string("content").unwrap_or_default(),
                tags(),
            );
            if op.get("pinned").and_then(serde_json::Value::as_bool) == Some(true) {
                self.set_note_pinned(id, true);
            }
            return Ok(self.organizer.note(id).is_some());
        }
        if is_task && action == "create" {
            let title = string("title").ok_or_else(|| "创建任务需要 title".to_owned())?;
            let list = if let Some(raw) = op.get("list_id").and_then(serde_json::Value::as_u64) {
                ListId(raw)
            } else if let Some(name) = string("list_name") {
                self.organizer
                    .lists
                    .iter()
                    .find(|list| list.name == name)
                    .map(|list| list.id)
                    .ok_or_else(|| format!("清单不存在：{name}"))?
            } else {
                ListId::INBOX
            };
            if !list.is_inbox() && self.organizer.list(list).is_none() {
                return Err(format!("清单不存在：{}", list.0));
            }
            let id = self.create_task_in(list, title);
            if let Some(content) = string("content") {
                self.update_task_content(
                    id,
                    self.organizer
                        .task(id)
                        .map(|t| t.title.clone())
                        .unwrap_or_default(),
                    content,
                );
            }
            self.set_task_tags(id, tags());
            if let Some(priority) = op.get("priority").and_then(serde_json::Value::as_i64) {
                if !(0..=3).contains(&priority) {
                    return Err("priority 必须是 0–3".to_owned());
                }
                self.set_task_priority(id, Priority::from_slot(priority as i32));
            }
            if op.get("due_date").is_some() {
                self.set_task_due(id, string("due_date"));
            }
            if op.get("completed").and_then(serde_json::Value::as_bool) == Some(true) {
                self.set_task_done(id, true);
            }
            return Ok(self.organizer.task(id).is_some());
        }
        if is_task {
            let id = resolve_organizer_task(&self.organizer, op)?;
            let before = self
                .organizer
                .task(id)
                .cloned()
                .ok_or_else(|| "任务不存在".to_owned())?;
            match action.as_str() {
                "update" => {
                    let title = string("title").unwrap_or(before.title.clone());
                    let notes = string("content").unwrap_or(before.notes.clone());
                    self.update_task_content(id, title, notes);
                    if let Some(repeat) =
                        string("repeat").and_then(|value| Repeat::try_from_str(&value))
                    {
                        self.set_task_repeat(id, repeat);
                    }
                    if op.get("tags").is_some() {
                        self.set_task_tags(id, tags());
                    }
                    if let Some(priority) = op.get("priority").and_then(serde_json::Value::as_i64) {
                        if !(0..=3).contains(&priority) {
                            return Err("priority 必须是 0–3".to_owned());
                        }
                        self.set_task_priority(id, Priority::from_slot(priority as i32));
                    }
                    if op.get("due_date").is_some() || op.get("clear_due").is_some() {
                        self.set_task_due(
                            id,
                            if op.get("clear_due").and_then(serde_json::Value::as_bool)
                                == Some(true)
                            {
                                None
                            } else {
                                string("due_date")
                            },
                        );
                    }
                    if op
                        .get("completed")
                        .and_then(serde_json::Value::as_bool)
                        .is_some()
                    {
                        self.set_task_done(id, op["completed"].as_bool().unwrap_or(false));
                    }
                    if op.get("list_id").is_some() || op.get("list_name").is_some() {
                        let list = if let Some(raw) =
                            op.get("list_id").and_then(serde_json::Value::as_u64)
                        {
                            ListId(raw)
                        } else {
                            let name = string("list_name")
                                .ok_or_else(|| "move 需要 list_name".to_owned())?;
                            if name == "收集箱" {
                                ListId::INBOX
                            } else {
                                self.organizer
                                    .lists
                                    .iter()
                                    .find(|list| list.name == name)
                                    .map(|list| list.id)
                                    .ok_or_else(|| format!("清单不存在：{name}"))?
                            }
                        };
                        if !list.is_inbox() && self.organizer.list(list).is_none() {
                            return Err(format!("清单不存在：{}", list.0));
                        }
                        self.set_task_list(id, list);
                    }
                }
                "add_tags" | "remove_tags" | "set_tags" => {
                    let mut next = before.tags.clone();
                    for tag in tags() {
                        match action.as_str() {
                            "add_tags" if !next.contains(&tag) => next.push(tag),
                            "remove_tags" => next.retain(|old| old != &tag),
                            _ => {}
                        }
                    }
                    if action == "set_tags" {
                        next = tags();
                    }
                    self.set_task_tags(id, next);
                }
                "set_completed" => {
                    self.set_task_done(
                        id,
                        op.get("completed")
                            .and_then(serde_json::Value::as_bool)
                            .ok_or_else(|| "set_completed 需要 completed".to_owned())?,
                    );
                }
                "move" => {
                    let list =
                        if let Some(raw) = op.get("list_id").and_then(serde_json::Value::as_u64) {
                            ListId(raw)
                        } else {
                            let name = string("list_name")
                                .ok_or_else(|| "move 需要 list_id 或 list_name".to_owned())?;
                            if name == "收集箱" {
                                ListId::INBOX
                            } else {
                                self.organizer
                                    .lists
                                    .iter()
                                    .find(|l| l.name == name)
                                    .map(|l| l.id)
                                    .ok_or_else(|| format!("清单不存在：{name}"))?
                            }
                        };
                    if !list.is_inbox() && self.organizer.list(list).is_none() {
                        return Err(format!("清单不存在：{}", list.0));
                    }
                    self.set_task_list(id, list);
                }
                "set_priority" => {
                    self.set_task_priority(
                        id,
                        Priority::from_slot({
                            let priority =
                                op.get("priority")
                                    .and_then(serde_json::Value::as_i64)
                                    .ok_or_else(|| "set_priority 需要 priority".to_owned())?;
                            if !(0..=3).contains(&priority) {
                                return Err("priority 必须是 0–3".to_owned());
                            }
                            priority as i32
                        }),
                    );
                }
                "set_due" => {
                    if op.get("clear_due").and_then(serde_json::Value::as_bool) == Some(true) {
                        self.set_task_due(id, None);
                    } else {
                        self.set_task_due(
                            id,
                            Some(
                                string("due_date").ok_or_else(|| {
                                    "set_due 需要 due_date 或 clear_due".to_owned()
                                })?,
                            ),
                        );
                    }
                }
                "add_subtask" => {
                    self.add_subtask(id, string("title").unwrap_or_default());
                }
                "set_subtask" => {
                    let subtask_id = op
                        .get("subtask_id")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| "set_subtask 需要 subtask_id".to_owned())?;
                    if !before
                        .subtasks
                        .iter()
                        .any(|subtask| subtask.id == subtask_id)
                    {
                        return Err(format!("子任务不存在：{subtask_id}"));
                    }
                    let mut changed = false;
                    if let Some(done) = op.get("completed").and_then(serde_json::Value::as_bool) {
                        changed |= self.set_subtask_done(id, subtask_id, done);
                    }
                    if let Some(title) = string("title") {
                        changed |= self.set_subtask_title(id, subtask_id, title);
                    }
                    if !changed {
                        return Ok(false);
                    }
                }
                "remove_subtask" => {
                    let subtask_id = op
                        .get("subtask_id")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| "remove_subtask 需要 subtask_id".to_owned())?;
                    if !before
                        .subtasks
                        .iter()
                        .any(|subtask| subtask.id == subtask_id)
                    {
                        return Err(format!("子任务不存在：{subtask_id}"));
                    }
                    self.delete_subtask(id, subtask_id);
                }
                "comment" => {
                    let text =
                        string("content").ok_or_else(|| "comment 需要 content".to_owned())?;
                    let note = if before.notes.trim().is_empty() {
                        text
                    } else {
                        format!("{}\n\n{}", before.notes, text)
                    };
                    self.update_task_content(id, before.title, note);
                }
                "delete" => {
                    self.set_task_trashed(id, true);
                }
                "restore" => {
                    self.set_task_trashed(id, false);
                }
                other => return Err(format!("任务不支持动作 {other}")),
            }
            return Ok(self.organizer.task(id).is_some());
        }
        let id = resolve_organizer_note(&self.organizer, op)?;
        let before = self
            .organizer
            .note(id)
            .cloned()
            .ok_or_else(|| "笔记不存在".to_owned())?;
        match action.as_str() {
            "update" => {
                self.update_note_editor(
                    id,
                    string("title").unwrap_or(before.title.clone()),
                    string("content").unwrap_or(before.body.clone()),
                    if op.get("tags").is_some() {
                        tags()
                    } else {
                        before.tags.clone()
                    },
                );
                if let Some(pinned) = op.get("pinned").and_then(serde_json::Value::as_bool) {
                    self.set_note_pinned(id, pinned);
                }
            }
            "add_tags" | "remove_tags" | "set_tags" => {
                let mut next = before.tags.clone();
                for tag in tags() {
                    match action.as_str() {
                        "add_tags" if !next.contains(&tag) => next.push(tag),
                        "remove_tags" => next.retain(|old| old != &tag),
                        _ => {}
                    }
                }
                if action == "set_tags" {
                    next = tags();
                }
                self.set_note_tags(id, next);
            }
            "comment" => {
                self.create_note_reply(
                    id,
                    string("content").ok_or_else(|| "comment 需要 content".to_owned())?,
                );
            }
            "delete" => {
                self.set_note_trashed(id, true);
            }
            "restore" => {
                self.set_note_trashed(id, false);
            }
            other => return Err(format!("笔记不支持动作 {other}")),
        };
        Ok(self.organizer.note(id).is_some())
    }
    fn update_task(&mut self, id: TaskId, update: impl FnOnce(&mut Task)) -> bool {
        let Some(before) = self.organizer.task(id).cloned() else {
            return false;
        };
        let mut after = before.clone();
        update(&mut after);
        if before == after {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        after.edited = now.as_secs().min(i64::MAX as u64) as i64;
        after.rev = organizer::rev(now.as_millis().min(i64::MAX as u128) as i64, "quire-gpui");
        let Some(entry) = command::plan(
            &mut self.document,
            ORGANIZER_STACK,
            Command::UpdateTask { id, before, after },
        ) else {
            return false;
        };
        self.apply_organizer_entry(entry);
        true
    }
    fn apply_organizer_entry(&mut self, entry: Entry) {
        self.document.apply(&entry.apply);
        self.apply_organizer_changes(&entry.apply);
        self.persistence.record(entry.apply.clone());
        if let Some(batch) = &mut self.organizer_batch {
            batch.apply.extend(entry.apply);
            let mut revert = entry.revert;
            revert.append(&mut batch.revert);
            batch.revert = revert;
        } else {
            self.history.push(ORGANIZER_STACK, entry);
        }
    }
    fn apply_organizer_changes(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::NoteAdded(note) => self.organizer.notes.push(note.clone()),
                Change::NoteUpdated(note) => {
                    if let Some(existing) =
                        self.organizer.notes.iter_mut().find(|n| n.id == note.id)
                    {
                        *existing = note.clone();
                    }
                }
                Change::NoteDeleted { id } => self.organizer.notes.retain(|note| note.id != *id),
                Change::TaskAdded(task) => self.organizer.tasks.push(task.clone()),
                Change::TaskUpdated(task) => {
                    if let Some(existing) =
                        self.organizer.tasks.iter_mut().find(|t| t.id == task.id)
                    {
                        *existing = task.clone();
                    }
                }
                Change::TaskDeleted { id } => self.organizer.tasks.retain(|task| task.id != *id),
                Change::TaskListAdded(list) => self.organizer.lists.push(list.clone()),
                Change::TaskListUpdated(list) => {
                    if let Some(existing) =
                        self.organizer.lists.iter_mut().find(|l| l.id == list.id)
                    {
                        *existing = list.clone();
                    }
                }
                Change::TaskListDeleted { id } => {
                    self.organizer.lists.retain(|list| list.id != *id)
                }
                _ => {}
            }
        }
    }
    pub fn undo_organizer(&mut self) -> bool {
        let Some(entry) = self.history.undo(ORGANIZER_STACK) else {
            return false;
        };
        self.document.apply(&entry.revert);
        self.apply_organizer_changes(&entry.revert);
        self.persistence.record(entry.revert);
        true
    }
    pub fn redo_organizer(&mut self) -> bool {
        let Some(entry) = self.history.redo(ORGANIZER_STACK) else {
            return false;
        };
        self.document.apply(&entry.apply);
        self.apply_organizer_changes(&entry.apply);
        self.persistence.record(entry.apply);
        true
    }
    pub fn set_block_folded(&mut self, id: BlockId, folded: bool) {
        let Some(block) = self.document.block(id) else {
            return;
        };
        if block.folded == folded {
            return;
        }
        self.end_typing();
        if let Some(entry) =
            command::plan(&mut self.document, self.page.id, Command::ToggleFold { id })
        {
            self.apply_entry(entry);
        }
    }
    pub fn set_link(&mut self, id: BlockId, start: usize, end: usize, url: String) {
        if self.page.locked {
            return;
        }
        self.end_typing();
        let Some(block) = self.document.block(id).cloned() else {
            return;
        };
        let (start, end) = (
            start.min(end).min(block.text.len()),
            start.max(end).min(block.text.len()),
        );
        if start == end || !block.text.is_char_boundary(start) || !block.text.is_char_boundary(end)
        {
            return;
        }
        let mut marks = Vec::new();
        for mark in &block.marks {
            if mark.kind != quire_core::core::types::MarkKind::Link
                || mark.end <= start
                || mark.start >= end
            {
                marks.push(mark.clone());
                continue;
            }
            if mark.start < start {
                let mut left = mark.clone();
                left.end = start;
                marks.push(left);
            }
            if mark.end > end {
                let mut right = mark.clone();
                right.start = end;
                marks.push(right);
            }
        }
        marks.push(Mark {
            start,
            end,
            kind: quire_core::core::types::MarkKind::Link,
            url,
            date: None,
        });
        marks.sort_by_key(|mark| (mark.start, mark.end));
        if marks == block.marks {
            return;
        }
        let entry = Entry {
            apply: vec![Change::BlockMarksSet { id, marks }],
            revert: vec![Change::BlockMarksSet {
                id,
                marks: block.marks,
            }],
        };
        self.document.apply(&entry.apply);
        self.persistence.record(entry.apply.clone());
        self.history.push(self.page.id, entry);
    }
    pub fn move_page(&mut self, id: PageId, delta: i32) -> bool {
        let Some(target) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
            .cloned()
        else {
            return false;
        };
        let mut siblings = self
            .pages
            .iter()
            .filter(|page| page.parent == target.parent && !page.template)
            .map(|page| page.id)
            .collect::<Vec<_>>();
        siblings.sort_by_key(|sibling| {
            self.pages
                .iter()
                .find(|page| page.id == *sibling)
                .map(|page| page.order)
        });
        let Some(current) = siblings.iter().position(|sibling| *sibling == id) else {
            return false;
        };
        let Some(destination) = current.checked_add_signed(delta as isize) else {
            return false;
        };
        if destination >= siblings.len() {
            return false;
        }
        siblings.remove(current);
        siblings.insert(destination, id);
        let mut changes = Vec::new();
        for (index, sibling) in siblings.into_iter().enumerate() {
            let order = OrderKey(OrderKey::FIRST.0 + index as u64 * OrderKey::STRIDE);
            if let Some(page) = self.pages.iter_mut().find(|page| page.id == sibling) {
                if page.order != order {
                    page.order = order;
                    changes.push(Change::PageMoved {
                        id: sibling,
                        parent: page.parent,
                        order,
                    });
                }
            }
        }
        self.pages.sort_by_key(|page| (page.parent, page.order));
        if let Some(active_page) = self.pages.iter().find(|page| page.id == self.page.id) {
            self.page = active_page.clone();
        }
        if changes.is_empty() {
            return false;
        }
        self.persistence.record(changes);
        true
    }

    /// Whether a page-tree drag may reparent `id` under `parent` (or to the
    /// workspace root). Templates, self-drops, cycles, missing targets, and
    /// no-op same-parent drops are rejected before GPUI highlights a target.
    pub fn can_move_page_under(&self, id: PageId, parent: Option<PageId>) -> bool {
        let Some(page) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
        else {
            return false;
        };
        if page.parent == parent || parent == Some(id) {
            return false;
        }
        let mut ancestor = parent;
        let mut visited = HashSet::new();
        while let Some(ancestor_id) = ancestor {
            if ancestor_id == id || !visited.insert(ancestor_id) {
                return false;
            }
            let Some(ancestor_page) = self
                .pages
                .iter()
                .find(|candidate| candidate.id == ancestor_id && !candidate.template)
            else {
                return false;
            };
            ancestor = ancestor_page.parent;
        }
        true
    }

    /// Reparent a page and its whole subtree to the end of the target's
    /// children. Sibling ordering keeps using the explicit move controls.
    pub fn move_page_under(&mut self, id: PageId, parent: Option<PageId>) -> bool {
        if !self.can_move_page_under(id, parent) {
            return false;
        }
        let insertion = self
            .pages
            .iter()
            .filter(|page| page.parent == parent && page.id != id && !page.template)
            .count();
        self.reparent_page(id, parent, Some(insertion))
    }

    /// Move a block and its entire core-managed subtree to another ordinary,
    /// writable page. The core command records one undoable cross-page change.
    pub fn move_block_to_page(&mut self, id: BlockId, target: PageId) -> bool {
        if self.page.locked || target == self.page.id {
            return false;
        }
        let Some(destination) = self
            .pages
            .iter()
            .find(|page| page.id == target && !page.template)
        else {
            return false;
        };
        if destination.locked
            || !self
                .document
                .block(id)
                .is_some_and(|block| block.page == self.page.id)
        {
            return false;
        }
        self.end_typing();
        let source = self.page.id;
        self.move_block_subtree_to_page(source, id, target, true)
    }

    /// The shared tail of every cross-page block move: plan against the source
    /// page, rebase the moved subtree after the destination's last block, then
    /// apply. `undoable` decides whether the move joins the source page's
    /// history: an explicit block move does, while a block that rides along
    /// with a page-tree move does not (page moves are not undoable).
    fn move_block_subtree_to_page(
        &mut self,
        source: PageId,
        id: BlockId,
        target: PageId,
        undoable: bool,
    ) -> bool {
        let Some(mut entry) = command::plan(
            &mut self.document,
            source,
            Command::MoveBlockToPage { id, page: target },
        ) else {
            return false;
        };
        // The core command appends the moved root after the target's last
        // top-level block and preserves descendant order keys. Rebase the
        // moved subtree after every target block so flat display ordering
        // cannot interleave a destination child between the new root/child.
        let last_target_order = self
            .document
            .page_blocks(target)
            .iter()
            .map(|block| block.order)
            .max();
        let Some(mut next_order) = OrderKey::between(last_target_order, None) else {
            return false;
        };
        let moved_count = entry
            .apply
            .iter()
            .filter(
                |change| matches!(change, Change::BlockMovedToPage { page, .. } if *page == target),
            )
            .count();
        let mut moved_index = 0;
        for change in &mut entry.apply {
            if let Change::BlockMovedToPage { page, order, .. } = change
                && *page == target
            {
                *order = next_order;
                moved_index += 1;
                if moved_index < moved_count {
                    let Some(order) = OrderKey::between(Some(next_order), None) else {
                        return false;
                    };
                    next_order = order;
                }
            }
        }
        self.document.apply(&entry.apply);
        self.persistence.record(entry.apply.clone());
        if undoable {
            self.history.push(source, entry);
        }
        true
    }

    /// Turn `block` into a `Page` block pointed at a brand-new child page of
    /// the open page — what the "+" menu and the "/页面" row mean (the old
    /// Slint app's `create_page_block`), matching Notion: the subpage appears
    /// at the row instead of asking the writer to pick an existing page.
    ///
    /// The child page and the converted row are one recorded batch. Undo only
    /// restores the row (kind, text, ref): creating a page is not an undoable
    /// block edit, exactly like the sidebar's new-page flow, so the page stays
    /// in the tree after Ctrl+Z.
    ///
    /// `title` names the child page; an empty one means 未命名. The caller
    /// hands in the line's words, so turning a written line into a page keeps
    /// them as the new page's title rather than dropping them.
    pub fn create_page_block(&mut self, id: BlockId, title: String) -> Option<PageId> {
        let block = self.document.block(id)?.clone();
        if self.page.locked
            || block.page != self.page.id
            || matches!(
                block.kind,
                BlockKind::Page | BlockKind::TableCell | BlockKind::Column | BlockKind::Database
            )
            || self
                .document
                .page_blocks(self.page.id)
                .iter()
                .any(|candidate| candidate.parent == Some(id))
            || block.parent.is_some_and(|parent| {
                self.document.block(parent).is_some_and(|parent| {
                    matches!(
                        parent.kind,
                        BlockKind::Column | BlockKind::TableCell | BlockKind::Table
                    )
                })
            })
        {
            return None;
        }
        self.end_typing();
        let parent = self.page.id;
        let child_id = PageId(self.pages.iter().map(|page| page.id.0).max().unwrap_or(0) + 1);
        let last_order = self
            .pages
            .iter()
            .filter(|page| page.parent == Some(parent) && !page.template)
            .map(|page| page.order)
            .max();
        let child = Page {
            kind: Default::default(),
            id: child_id,
            title: if title.trim().is_empty() {
                "未命名".into()
            } else {
                title.trim().to_owned()
            },
            parent: Some(parent),
            order: OrderKey::between(last_order, None).unwrap_or(OrderKey::FIRST),
            favorite: false,
            expanded: true,
            font: PageFont::Default,
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        };
        let block_apply = vec![
            Change::BlockTextSet {
                id,
                text: String::new(),
            },
            Change::BlockMarksSet {
                id,
                marks: Vec::new(),
            },
            Change::BlockKindSet {
                id,
                kind: BlockKind::Page,
            },
            Change::BlockRefSet {
                id,
                page: Some(child_id),
            },
        ];
        let block_revert = vec![
            Change::BlockRefSet { id, page: None },
            Change::BlockKindSet {
                id,
                kind: block.kind,
            },
            Change::BlockMarksSet {
                id,
                marks: block.marks.clone(),
            },
            Change::BlockTextSet {
                id,
                text: block.text.clone(),
            },
        ];
        let mut changes = vec![Change::PageCreated(child.clone())];
        changes.extend(block_apply.iter().cloned());
        self.document.apply(&changes);
        self.persistence.record(changes);
        self.history.push(
            self.page.id,
            Entry {
                apply: block_apply,
                revert: block_revert,
            },
        );
        self.document.set_page_blocks(child_id, Vec::new());
        self.pages.push(child);
        self.pages.sort_by_key(|page| (page.parent, page.order));
        Some(child_id)
    }

    /// Put `child` into `parent`'s body as a `Page` block. A tree move only
    /// rewrites `Page::parent`; without this the child exists in the sidebar
    /// but nowhere in the page the writer is looking at. Notion draws a
    /// subpage in both places, and so does the rest of this app once the row
    /// is a `Page` block.
    ///
    /// If the page already owns a body block in another page, that block is
    /// brought along instead of minting a second one; a page can then never
    /// show up twice. Page-tree edits are not undoable, so neither is the
    /// block that rides with them.
    fn ensure_child_page_block(&mut self, parent: PageId, child: PageId) {
        let Some((locked, kind)) = self
            .pages
            .iter()
            .find(|page| page.id == parent && !page.template)
            .map(|page| (page.locked, page.kind))
        else {
            return;
        };
        if locked || kind.is_board() {
            return;
        }
        if self.parent_body_has_card(parent, child) {
            return;
        }
        let existing = self
            .document
            .all_blocks()
            .find(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .cloned();
        if let Some(existing) = existing {
            let source = existing.page;
            let Some(source_locked) = self
                .pages
                .iter()
                .find(|page| page.id == source)
                .map(|page| page.locked)
            else {
                return;
            };
            if !source_locked && source != parent {
                self.move_block_subtree_to_page(source, existing.id, parent, false);
            }
            return;
        }
        // An unresolved "选择目标页面" row in this body is exactly a child-page
        // slot waiting for a target: adopt it instead of leaving a dead picker
        // above a second card for the same child.
        if let Some(placeholder) = self.page_placeholder(parent) {
            self.adopt_page_placeholder(placeholder, child);
            return;
        }
        self.append_child_page_block(parent, child);
    }

    /// The first top-level, untargeted `Page` row in `parent`'s body, if any.
    fn page_placeholder(&self, parent: PageId) -> Option<BlockId> {
        self.document
            .page_blocks(parent)
            .iter()
            .find(|block| {
                block.parent.is_none() && block.kind == BlockKind::Page && block.page_ref.is_none()
            })
            .map(|block| block.id)
    }

    /// Point an unresolved page row at `child`. The row keeps its place in the
    /// body, which is why an old picker is filled rather than duplicated.
    fn adopt_page_placeholder(&mut self, placeholder: BlockId, child: PageId) {
        let changes = vec![
            Change::BlockRefSet {
                id: placeholder,
                page: Some(child),
            },
            Change::BlockTextSet {
                id: placeholder,
                text: String::new(),
            },
            Change::BlockMarksSet {
                id: placeholder,
                marks: Vec::new(),
            },
        ];
        self.document.apply(&changes);
        self.persistence.record(changes);
    }

    /// Put a fresh `Page` row for `child` at the end of `parent`'s body.
    fn append_child_page_block(&mut self, parent: PageId, child: PageId) {
        // Append after the page's *last* block in display order, children
        // included: a toggle's children carry larger keys than the toggle
        // itself, and landing between them would split its subtree.
        let max = self
            .document
            .page_blocks(parent)
            .iter()
            .map(|block| block.order)
            .max();
        let mut order = OrderKey::between(max, None);
        if order.is_none() {
            self.document.renumber_page(parent);
            let max = self
                .document
                .page_blocks(parent)
                .iter()
                .map(|block| block.order)
                .max();
            order = OrderKey::between(max, None);
        }
        let Some(order) = order else {
            return;
        };
        let block = Block {
            id: self.document.alloc_block_id(),
            page: parent,
            parent: None,
            order,
            kind: BlockKind::Page,
            text: String::new(),
            checked: false,
            marks: Vec::new(),
            color: ColorKind::Default,
            background: ColorKind::Default,
            page_ref: Some(child),
            folded: false,
            attachment: None,
            img_percent: 100,
            columns: 0,
            lang: Lang::Plain,
            db_ref: None,
            sync_ref: None,
        };
        let change = Change::BlockInserted(block);
        self.document.apply(std::slice::from_ref(&change));
        self.persistence.record(vec![change]);
    }

    /// Whether `parent`'s body already draws `child` as a subpage row.
    fn parent_body_has_card(&self, parent: PageId, child: PageId) -> bool {
        self.document
            .page_blocks(parent)
            .iter()
            .any(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
    }

    /// One-time repair for libraries written before a subpage was drawn in
    /// its parent's body: every child page the parent has no `Page` block for
    /// gets one (an unresolved placeholder is adopted, never duplicated), so
    /// old drags and sidebar children show up like new ones.
    ///
    /// A page that is the face of a database record is not a subpage — the
    /// record row is its home — so those stay out of the body. A locked parent
    /// is left alone and the marker is not written, so the next open retries
    /// once the writer unlocks it.
    fn backfill_page_body_blocks(&mut self) {
        const KEY: &str = "gpui.page-body-blocks-v1";
        if self.setting(KEY) == Some("true") {
            return;
        }
        let mut record_pages = HashSet::new();
        for database in &self.databases.databases {
            let Ok(records) = self.repo.records_of(database.id) else {
                // A catalog this build cannot read is no reason to guess which
                // children are record faces: retry on the next open.
                return;
            };
            record_pages.extend(records.into_iter().filter_map(|record| record.page));
        }
        let mut children = self
            .pages
            .iter()
            .filter(|page| {
                !page.template && page.parent.is_some() && !record_pages.contains(&page.id)
            })
            .cloned()
            .collect::<Vec<_>>();
        children.sort_by_key(|page| (page.parent, page.order));
        // One pass over the document instead of a scan per child: a large
        // library repairs at open time in O(pages + blocks).
        let parents = self
            .pages
            .iter()
            .filter(|page| !page.template)
            .map(|page| page.id)
            .collect::<HashSet<_>>();
        let locked = self
            .pages
            .iter()
            .filter(|page| page.locked)
            .map(|page| page.id)
            .collect::<HashSet<_>>();
        let mut cards: HashMap<PageId, (PageId, BlockId)> = HashMap::new();
        let mut placeholders: HashMap<PageId, Vec<BlockId>> = HashMap::new();
        for block in self.document.all_blocks() {
            if block.kind != BlockKind::Page {
                continue;
            }
            match block.page_ref {
                Some(child) => {
                    cards.entry(child).or_insert((block.page, block.id));
                }
                None if block.parent.is_none() => {
                    placeholders.entry(block.page).or_default().push(block.id);
                }
                None => {}
            }
        }
        placeholders
            .values_mut()
            .for_each(|rows| rows.sort_unstable());
        let mut deferred = false;
        for child in children {
            let Some(parent) = child.parent else {
                continue;
            };
            if !parents.contains(&parent) {
                continue;
            }
            if locked.contains(&parent) {
                if !cards
                    .get(&child.id)
                    .is_some_and(|(host, _)| *host == parent)
                {
                    deferred = true;
                }
                continue;
            }
            if let Some((host, card)) = cards.get(&child.id).copied() {
                if host != parent && !locked.contains(&host) {
                    self.move_block_subtree_to_page(host, card, parent, false);
                }
                continue;
            }
            let placeholder = placeholders.get_mut(&parent).and_then(|rows| {
                if rows.is_empty() {
                    None
                } else {
                    Some(rows.remove(0))
                }
            });
            if let Some(placeholder) = placeholder {
                self.adopt_page_placeholder(placeholder, child.id);
                continue;
            }
            self.append_child_page_block(parent, child.id);
        }
        if !deferred {
            self.set_setting(KEY, "true");
        }
    }

    /// Move several top-most selected blocks (with their subtrees) to another
    /// page as ONE history entry. Descendants of an already-moving block are
    /// skipped — they ride along with their ancestor. Any planning failure
    /// aborts the whole batch, so a selection never moves half-way.
    pub fn move_blocks_to_page(&mut self, ids: &[BlockId], target: PageId) -> usize {
        if self.page.locked || target == self.page.id {
            return 0;
        }
        let Some(destination) = self
            .pages
            .iter()
            .find(|page| page.id == target && !page.template)
        else {
            return 0;
        };
        if destination.locked {
            return 0;
        }
        let source = self.page.id;
        let mut roots: Vec<BlockId> = Vec::new();
        for &id in ids {
            let Some(block) = self.document.block(id) else {
                continue;
            };
            if block.page != source {
                continue;
            }
            let mut ancestor = id;
            let covered = loop {
                match self.document.block(ancestor).and_then(|b| b.parent) {
                    Some(parent) => {
                        if roots.contains(&parent) {
                            break true;
                        }
                        ancestor = parent;
                    }
                    None => break false,
                }
            };
            if !covered {
                roots.push(id);
            }
        }
        if roots.is_empty() {
            return 0;
        }
        self.end_typing();
        let last_target_order = self
            .document
            .page_blocks(target)
            .iter()
            .map(|block| block.order)
            .max();
        let Some(mut next_order) = OrderKey::between(last_target_order, None) else {
            return 0;
        };
        let mut apply: Vec<Change> = Vec::new();
        let mut reverts: Vec<Vec<Change>> = Vec::new();
        for &id in &roots {
            // Plans run against the not-yet-mutated document, which is safe:
            // the selected roots are disjoint subtrees, and the destination
            // order keys are rebased below for the whole batch in move order.
            let Some(mut entry) = command::plan(
                &mut self.document,
                source,
                Command::MoveBlockToPage { id, page: target },
            ) else {
                return 0;
            };
            for change in &mut entry.apply {
                if let Change::BlockMovedToPage { page, order, .. } = change
                    && *page == target
                {
                    *order = next_order;
                    if let Some(order) = OrderKey::between(Some(next_order), None) {
                        next_order = order;
                    }
                }
            }
            apply.extend(entry.apply);
            reverts.push(entry.revert);
        }
        let mut revert = Vec::new();
        for part in reverts.into_iter().rev() {
            revert.extend(part);
        }
        self.document.apply(&apply);
        self.persistence.record(apply.clone());
        self.history.push(source, Entry { apply, revert });
        roots.len()
    }
    pub fn indent_page(&mut self, id: PageId) -> bool {
        let Some(page) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
        else {
            return false;
        };
        let mut siblings = self
            .pages
            .iter()
            .filter(|candidate| candidate.parent == page.parent && !candidate.template)
            .collect::<Vec<_>>();
        siblings.sort_by_key(|candidate| candidate.order);
        let Some(index) = siblings.iter().position(|candidate| candidate.id == id) else {
            return false;
        };
        let Some(previous) = index.checked_sub(1).and_then(|index| siblings.get(index)) else {
            return false;
        };
        self.reparent_page(id, Some(previous.id), None)
    }
    pub fn outdent_page(&mut self, id: PageId) -> bool {
        let Some(page) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
        else {
            return false;
        };
        let Some(parent_id) = page.parent else {
            return false;
        };
        let Some(parent) = self
            .pages
            .iter()
            .find(|candidate| candidate.id == parent_id)
        else {
            return false;
        };
        let destination_parent = parent.parent;
        let mut siblings = self
            .pages
            .iter()
            .filter(|candidate| {
                candidate.parent == destination_parent && candidate.id != id && !candidate.template
            })
            .collect::<Vec<_>>();
        siblings.sort_by_key(|candidate| candidate.order);
        let insertion = siblings
            .iter()
            .position(|candidate| candidate.id == parent_id)
            .map_or(siblings.len(), |index| index + 1);
        self.reparent_page(id, destination_parent, Some(insertion))
    }
    fn reparent_page(
        &mut self,
        id: PageId,
        parent: Option<PageId>,
        insertion: Option<usize>,
    ) -> bool {
        let Some(target) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
            .cloned()
        else {
            return false;
        };
        if parent == Some(id)
            || target.parent == parent
            || parent.is_some_and(|parent_id| {
                !self
                    .pages
                    .iter()
                    .any(|page| page.id == parent_id && !page.template)
            })
        {
            return false;
        }
        let mut ancestor = parent;
        let mut visited = HashSet::new();
        while let Some(ancestor_id) = ancestor {
            if ancestor_id == id || !visited.insert(ancestor_id) {
                return false;
            }
            ancestor = self
                .pages
                .iter()
                .find(|page| page.id == ancestor_id)
                .and_then(|page| page.parent);
        }

        let mut siblings = self
            .pages
            .iter()
            .filter(|page| page.parent == parent && page.id != id && !page.template)
            .map(|page| page.id)
            .collect::<Vec<_>>();
        siblings.sort_by_key(|sibling| {
            self.pages
                .iter()
                .find(|page| page.id == *sibling)
                .map(|page| page.order)
        });
        let index = insertion.unwrap_or(siblings.len()).min(siblings.len());
        siblings.insert(index, id);
        let mut changes = Vec::new();
        for (index, sibling) in siblings.into_iter().enumerate() {
            let order = OrderKey(OrderKey::FIRST.0 + index as u64 * OrderKey::STRIDE);
            let Some(page) = self.pages.iter_mut().find(|page| page.id == sibling) else {
                continue;
            };
            let next_parent = parent;
            if page.parent != next_parent || page.order != order {
                page.parent = next_parent;
                page.order = order;
                changes.push(Change::PageMoved {
                    id: sibling,
                    parent: next_parent,
                    order,
                });
            }
        }
        if let Some(parent_id) = parent
            && let Some(parent_page) = self.pages.iter_mut().find(|page| page.id == parent_id)
            && !parent_page.expanded
        {
            parent_page.expanded = true;
            changes.push(Change::PageExpandedSet {
                id: parent_id,
                expanded: true,
            });
        }
        self.pages.sort_by_key(|page| (page.parent, page.order));
        if let Some(active_page) = self.pages.iter().find(|page| page.id == self.page.id) {
            self.page = active_page.clone();
        }
        if changes.is_empty() {
            return false;
        }
        self.persistence.record(changes);
        if let Some(parent_id) = parent {
            // The row the writer dragged under a page has to appear in that
            // page's body, not only in the tree.
            self.ensure_child_page_block(parent_id, id);
        }
        true
    }
    /// The page and everything under it.
    ///
    /// A page delete takes the whole subtree with it, so every question about
    /// what a delete would remove — the view's tree, the guard below — asks
    /// here instead of walking the tree a second way.
    pub fn page_subtree(&self, id: PageId) -> Vec<PageId> {
        let mut subtree = vec![id];
        let mut cursor = 0;
        while cursor < subtree.len() {
            let parent = subtree[cursor];
            for child in self
                .pages
                .iter()
                .filter(|page| page.parent == Some(parent) && !page.template)
            {
                if !subtree.contains(&child.id) {
                    subtree.push(child.id);
                }
            }
            cursor += 1;
        }
        subtree
    }

    /// Whether a delete of this page would go through.
    ///
    /// The last document stays: a library with no page has no home. The check
    /// lives here so the view can refuse *before* it promises a delete it
    /// could not keep — a toast that says "已删除" for a page that is still
    /// there is worse than no toast at all.
    pub fn can_delete_page(&self, id: PageId) -> bool {
        if !self
            .pages
            .iter()
            .any(|page| page.id == id && !page.template)
        {
            return false;
        }
        let subtree = self.page_subtree(id);
        self.pages
            .iter()
            .filter(|page| !page.template && !subtree.contains(&page.id))
            .count()
            > 0
    }

    pub fn delete_page(&mut self, id: PageId) -> bool {
        let Some(target) = self
            .pages
            .iter()
            .find(|page| page.id == id && !page.template)
            .cloned()
        else {
            return false;
        };
        let subtree = self.page_subtree(target.id);
        let remaining = self
            .pages
            .iter()
            .filter(|page| !page.template && !subtree.contains(&page.id))
            .count();
        if remaining == 0 {
            return false;
        }

        self.end_typing();
        self.persistence.record(vec![Change::PageDeleted { id }]);
        for page_id in &subtree {
            if let Some(versions) = self.page_versions.remove(&page_id.0) {
                let mut changes = Vec::with_capacity(versions.len() * 2);
                for (created, _) in versions {
                    let _ = quire_core::storage::versions::remove(
                        &self.path,
                        page_id.0 as i64,
                        created,
                    );
                    changes.push(Change::MetaDelete {
                        key: quire_core::storage::versions::label_key(page_id.0 as i64, created),
                    });
                    changes.push(Change::MetaDelete {
                        key: quire_core::storage::versions::files_key(page_id.0 as i64, created),
                    });
                }
                self.persistence.record(changes);
            }
            self.document.drop_page(*page_id);
            // The board belongs to its page. Its in-memory row has to leave at
            // the same time as the page; SQLite's owner FK removes the stored
            // row through the same PageDeleted batch. Nodes on *other* boards
            // that pointed at this page stay as dangling links by design.
            if let Some(board) = self
                .boards
                .board_for_page(*page_id)
                .map(|board| board.uuid.clone())
            {
                self.boards.delete_board(&board);
            }
        }
        self.pages.retain(|page| !subtree.contains(&page.id));
        let recent = self
            .recent_pages()
            .iter()
            .map(|page_id| page_id.0.to_string())
            .collect::<Vec<_>>()
            .join(",");
        if self.setting("gpui.recent-pages") != Some(recent.as_str()) {
            self.set_setting("gpui.recent-pages", recent);
        }

        if subtree.contains(&self.page.id) {
            self.page = target
                .parent
                .filter(|parent| !subtree.contains(parent))
                .and_then(|parent| self.pages.iter().find(|page| page.id == parent).cloned())
                .or_else(|| {
                    self.pages
                        .iter()
                        .filter(|page| !page.template)
                        .min_by_key(|page| page.order)
                        .cloned()
                })
                .expect("at least one non-template page remains");
            self.ensure_page_has_block();
            self.visit_page(self.page.id);
        }
        true
    }
    fn ensure_page_has_block(&mut self) {
        if !self.page.kind.is_board() && self.blocks().is_empty() && !self.page.locked {
            let command = Command::AppendBlock {
                kind: BlockKind::Paragraph,
                text: String::new(),
            };
            if let Some(entry) = command::plan(&mut self.document, self.page.id, command) {
                self.document.apply(&entry.apply);
                self.persistence.record(entry.apply);
            }
        }
    }
    pub fn editable(&self, id: BlockId) -> bool {
        !self.page.locked
            && self.document.block(id).is_some_and(|b| {
                let simple_kind = matches!(
                    b.kind,
                    BlockKind::Paragraph
                        | BlockKind::Heading1
                        | BlockKind::Heading2
                        | BlockKind::Heading3
                        | BlockKind::Bullet
                        | BlockKind::Numbered
                        | BlockKind::Todo
                        | BlockKind::Quote
                        | BlockKind::Code
                        | BlockKind::Callout
                        | BlockKind::Toggle
                        | BlockKind::Embed
                        | BlockKind::Math
                );
                let valid_child = b.parent.is_some_and(|parent| {
                    self.document.block(parent).is_some_and(|parent| {
                        parent.kind == BlockKind::Toggle
                            || parent.kind == BlockKind::Column
                            || (matches!(
                                b.kind,
                                BlockKind::Bullet | BlockKind::Numbered | BlockKind::Todo
                            ) && matches!(
                                parent.kind,
                                BlockKind::Bullet | BlockKind::Numbered | BlockKind::Todo
                            ))
                    })
                });
                let table_cell = b.kind == BlockKind::TableCell
                    && b.parent.is_some_and(|parent| {
                        self.document
                            .block(parent)
                            .is_some_and(|parent| parent.kind == BlockKind::Table)
                    });
                table_cell || (simple_kind && (b.parent.is_none() || valid_child))
            })
    }
    pub fn end_typing(&mut self) {
        if let Some((_, entry, _)) = self.typing.take() {
            self.history.push(self.page.id, entry);
        }
    }
    pub fn replace(&mut self, id: BlockId, text: String, boundary: bool) {
        if !self.editable(id) {
            return;
        }
        let now = Instant::now();
        if boundary
            || self.typing.as_ref().is_some_and(|(other, _, last)| {
                *other != id || now.duration_since(*last) > Duration::from_millis(600)
            })
        {
            self.end_typing();
        }
        let Some(mut entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::ReplaceText {
                id,
                text: text.clone(),
            },
        ) else {
            return;
        };
        if let Some(previous) = self.document.block(id) {
            let marks = adjust_marks(&previous.text, &text, &previous.marks);
            if marks != previous.marks {
                entry.apply.push(Change::BlockMarksSet { id, marks });
                entry.revert.insert(
                    0,
                    Change::BlockMarksSet {
                        id,
                        marks: previous.marks.clone(),
                    },
                );
            }
        }
        self.document.apply(&entry.apply);
        self.persistence.record(entry.apply.clone());
        if let Some((_, active, last)) = &mut self.typing {
            active.apply = entry.apply;
            *last = now;
        } else {
            self.typing = Some((id, entry, now));
        }
        if boundary {
            self.end_typing();
        }
    }
    /// Rewrites several blocks as one undo entry. Find & replace works a whole
    /// page at a time, and a Ctrl+Z that only handed the last block back would
    /// leave the page half-replaced — which is exactly what the status line
    /// promises against. Returns the blocks it actually wrote.
    pub fn replace_many(&mut self, edits: Vec<(BlockId, String)>) -> Vec<BlockId> {
        if self.page.locked {
            return Vec::new();
        }
        self.end_typing();
        let mut apply = Vec::new();
        let mut revert = Vec::new();
        let mut written = Vec::new();
        for (id, text) in edits {
            if !self.editable(id) {
                continue;
            }
            let Some(mut entry) = command::plan(
                &mut self.document,
                self.page.id,
                Command::ReplaceText {
                    id,
                    text: text.clone(),
                },
            ) else {
                continue;
            };
            if let Some(previous) = self.document.block(id) {
                let marks = adjust_marks(&previous.text, &text, &previous.marks);
                if marks != previous.marks {
                    entry.apply.push(Change::BlockMarksSet { id, marks });
                    entry.revert.insert(
                        0,
                        Change::BlockMarksSet {
                            id,
                            marks: previous.marks.clone(),
                        },
                    );
                }
            }
            self.document.apply(&entry.apply);
            if entry.apply.is_empty() {
                continue;
            }
            apply.extend(entry.apply.clone());
            revert.extend(entry.revert);
            written.push(id);
        }
        if apply.is_empty() {
            return written;
        }
        self.persistence.record(apply.clone());
        self.history.push(
            self.page.id,
            Entry {
                apply,
                revert: revert.clone(),
            },
        );
        written
    }
    /// Toggle one inline mark over a range that may span blocks. Every block's
    /// selected slice gets its own `ToggleMark` planned against the pre-state,
    /// and all of them share one history entry, so Ctrl+Z gives the whole
    /// selection back at once.
    pub fn toggle_marks_range(
        &mut self,
        kind: MarkKind,
        start: BlockId,
        start_byte: usize,
        end: BlockId,
        end_byte: usize,
    ) -> bool {
        if self.page.locked {
            return false;
        }
        let start_block = self.document.block(start).map(|b| b.text.len());
        let end_block = self.document.block(end).map(|b| b.text.len());
        let (Some(start_len), Some(end_len)) = (start_block, end_block) else {
            return false;
        };
        let mut start_index = match self.document.index_of(self.page.id, start) {
            Some(index) => index,
            None => return false,
        };
        let mut end_index = match self.document.index_of(self.page.id, end) {
            Some(index) => index,
            None => return false,
        };
        let mut start_byte = snap_left(
            self.document
                .block(start)
                .map_or("", |block| block.text.as_str()),
            start_byte.min(start_len),
        );
        let mut end_byte = snap_left(
            self.document
                .block(end)
                .map_or("", |block| block.text.as_str()),
            end_byte.min(end_len),
        );
        if start_index > end_index || (start_index == end_index && start_byte > end_byte) {
            std::mem::swap(&mut start_index, &mut end_index);
            std::mem::swap(&mut start_byte, &mut end_byte);
        }
        self.end_typing();
        let mut apply = Vec::new();
        let mut revert = Vec::new();
        for index in start_index..=end_index {
            let Some(id) = self
                .document
                .page_blocks(self.page.id)
                .get(index)
                .map(|block| block.id)
            else {
                continue;
            };
            if !self.editable(id) {
                continue;
            }
            let len = match self.document.block(id) {
                Some(block) => block.text.len(),
                None => continue,
            };
            let from = if index == start_index {
                start_byte.min(len)
            } else {
                0
            };
            let to = if index == end_index {
                end_byte.min(len)
            } else {
                len
            };
            if from >= to {
                continue;
            }
            if let Some(entry) = command::plan(
                &mut self.document,
                self.page.id,
                Command::ToggleMark {
                    id,
                    start: from,
                    end: to,
                    kind,
                    url: String::new(),
                    date: None,
                },
            ) {
                apply.extend(entry.apply);
                revert.extend(entry.revert);
            }
        }
        if apply.is_empty() {
            return false;
        }
        revert.reverse();
        self.document.apply(&apply);
        self.persistence.record(apply.clone());
        self.history.push(self.page.id, Entry { apply, revert });
        true
    }

    /// Replace one range that may span blocks, as a single undo step: the
    /// prefix of the first block and the suffix of the last one merge, every
    /// block between them (and the last one) disappears, and `insert` lands at
    /// the seam. With an empty `insert` this is "delete the selection".
    /// Returns the surviving block and the caret byte after the write.
    pub fn replace_document_range(
        &mut self,
        start: BlockId,
        start_byte: usize,
        end: BlockId,
        end_byte: usize,
        insert: &str,
    ) -> Option<(BlockId, usize)> {
        if self.page.locked {
            return None;
        }
        let mut start_block = self.document.block(start)?.clone();
        let mut end_block = self.document.block(end)?.clone();
        let mut start_byte = snap_left(&start_block.text, start_byte);
        let mut end_byte = snap_left(&end_block.text, end_byte);
        let mut start_index = self.document.index_of(self.page.id, start)?;
        let mut end_index = self.document.index_of(self.page.id, end)?;
        if start_index > end_index || (start_index == end_index && start_byte > end_byte) {
            std::mem::swap(&mut start_index, &mut end_index);
            std::mem::swap(&mut start_byte, &mut end_byte);
            std::mem::swap(&mut start_block, &mut end_block);
        }
        self.end_typing();
        if start_index == end_index {
            let text = format!(
                "{}{}{}",
                &start_block.text[..start_byte],
                insert,
                &start_block.text[end_byte..]
            );
            if text == start_block.text {
                return Some((start_block.id, start_byte));
            }
            let mut entry = command::plan(
                &mut self.document,
                self.page.id,
                Command::ReplaceText {
                    id: start_block.id,
                    text: text.clone(),
                },
            )?;
            let marks = marks_through_replacement(
                &start_block.marks,
                start_byte..end_byte,
                insert.len(),
                0,
            );
            if marks != start_block.marks {
                entry.apply.push(Change::BlockMarksSet {
                    id: start_block.id,
                    marks,
                });
                entry.revert.insert(
                    0,
                    Change::BlockMarksSet {
                        id: start_block.id,
                        marks: start_block.marks,
                    },
                );
            }
            self.document.apply(&entry.apply);
            self.persistence.record(entry.apply.clone());
            self.history.push(self.page.id, entry);
            return Some((start_block.id, start_byte + insert.len()));
        }
        let prefix = &start_block.text[..start_byte];
        let suffix = &end_block.text[end_byte..];
        let text = format!("{prefix}{insert}{suffix}");
        let mut apply = Vec::new();
        let mut revert = Vec::new();
        if let Some(mut entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::ReplaceText {
                id: start_block.id,
                text: text.clone(),
            },
        ) {
            let mut marks = marks_through_replacement(
                &start_block.marks,
                start_byte..start_block.text.len(),
                insert.len(),
                0,
            );
            marks.extend(marks_through_replacement(
                &end_block.marks,
                0..end_byte,
                0,
                prefix.len() + insert.len(),
            ));
            if marks != start_block.marks {
                entry.apply.push(Change::BlockMarksSet {
                    id: start_block.id,
                    marks,
                });
                entry.revert.insert(
                    0,
                    Change::BlockMarksSet {
                        id: start_block.id,
                        marks: start_block.marks,
                    },
                );
            }
            apply.extend(entry.apply);
            revert.extend(entry.revert);
        }
        let delete_ids = (start_index + 1..=end_index)
            .filter_map(|index| {
                self.document
                    .page_blocks(self.page.id)
                    .get(index)
                    .map(|block| (block.id, block.parent))
            })
            .collect::<Vec<_>>();
        // A parent delete takes its subtree with it; planning the child as
        // well would name the same row twice. Only the outermost blocks in the
        // range are deleted.
        let mut roots = Vec::new();
        for (id, parent) in &delete_ids {
            let mut ancestor = *parent;
            let mut covered = false;
            while let Some(parent_id) = ancestor {
                if delete_ids
                    .iter()
                    .any(|(candidate, _)| *candidate == parent_id)
                {
                    covered = true;
                    break;
                }
                ancestor = self
                    .document
                    .block(parent_id)
                    .and_then(|block| block.parent);
            }
            if !covered {
                roots.push(*id);
            }
        }
        for id in roots {
            if let Some(entry) = command::plan(
                &mut self.document,
                self.page.id,
                Command::DeleteBlock { id },
            ) {
                apply.extend(entry.apply);
                revert.extend(entry.revert);
            }
        }
        if apply.is_empty() {
            return Some((start_block.id, start_byte + insert.len()));
        }
        revert.reverse();
        self.document.apply(&apply);
        self.persistence.record(apply.clone());
        self.history.push(self.page.id, Entry { apply, revert });
        Some((start_block.id, start_byte + insert.len()))
    }

    pub fn convert_prefix(&mut self, id: BlockId, text: String, kind: BlockKind) {
        self.replace(id, text, false);
        let Some(entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SetBlockType { id, kind },
        ) else {
            return;
        };
        self.document.apply(&entry.apply);
        self.persistence.record(entry.apply.clone());
        if let Some((typing_id, typing, _)) = &mut self.typing
            && *typing_id == id
        {
            typing.apply.extend(entry.apply);
            let mut revert = entry.revert;
            revert.append(&mut typing.revert);
            typing.revert = revert;
        } else {
            self.history.push(self.page.id, entry);
        }
    }
    pub fn execute(&mut self, command: Command) {
        if self.page.locked {
            return;
        }
        self.end_typing();
        match command {
            Command::SplitBlock { id, caret } => {
                self.split(id, caret);
                return;
            }
            Command::MergeBackward { id } => {
                self.merge(id);
                return;
            }
            command => {
                if let Some(changes) =
                    command::exec(&mut self.document, &mut self.history, self.page.id, command)
                {
                    self.persistence.record(changes);
                }
            }
        }
    }
    fn apply_entry(&mut self, entry: Entry) {
        self.document.apply(&entry.apply);
        self.persistence.record(entry.apply.clone());
        self.history.push(self.page.id, entry);
    }
    fn split(&mut self, id: BlockId, caret: usize) {
        let Some(old) = self.document.block(id).cloned() else {
            return;
        };
        let Some(mut entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::SplitBlock { id, caret },
        ) else {
            return;
        };
        let split_at = snap_left(&old.text, caret);
        let (left, right) = split_marks(&old.marks, split_at);
        let Some(inserted) = entry.apply.iter_mut().find_map(|change| match change {
            Change::BlockInserted(block) => Some(block),
            _ => None,
        }) else {
            return;
        };
        // Enter at the end of a heading starts the body: the tail block is a
        // paragraph, the way a word processor's heading style hands the next
        // line to Normal. A split inside the heading text keeps both halves
        // as headings so the words after the caret are not silently demoted.
        if split_at == old.text.len()
            && matches!(
                old.kind,
                BlockKind::Heading1 | BlockKind::Heading2 | BlockKind::Heading3
            )
        {
            inserted.kind = BlockKind::Paragraph;
        }
        inserted.marks = right;
        entry.apply.push(Change::BlockMarksSet { id, marks: left });
        entry.revert.push(Change::BlockMarksSet {
            id,
            marks: old.marks,
        });
        self.apply_entry(entry);
    }
    fn merge(&mut self, id: BlockId) {
        let Some(index) = self.document.index_of(self.page.id, id) else {
            return;
        };
        let Some(current) = self.document.page_blocks(self.page.id).get(index).cloned() else {
            return;
        };
        let previous = index
            .checked_sub(1)
            .and_then(|i| self.document.page_blocks(self.page.id).get(i))
            .cloned();
        let Some(mut entry) = command::plan(
            &mut self.document,
            self.page.id,
            Command::MergeBackward { id },
        ) else {
            return;
        };
        if let Some(previous) = previous {
            let mut marks = previous.marks.clone();
            marks.extend(current.marks.iter().cloned().map(|mut mark| {
                mark.start += previous.text.len();
                mark.end += previous.text.len();
                mark
            }));
            entry.apply.push(Change::BlockMarksSet {
                id: previous.id,
                marks,
            });
            entry.revert.push(Change::BlockMarksSet {
                id: previous.id,
                marks: previous.marks,
            });
        }
        self.apply_entry(entry);
    }
    pub fn undo(&mut self) {
        self.end_typing();
        if let Some(changes) = command::undo(&mut self.document, &mut self.history, self.page.id) {
            let database_change = changes.iter().any(is_database_change);
            self.apply_database_changes(&changes);
            self.persistence.record(changes);
            if database_change {
                let _ = self.persistence.force_flush();
            }
        }
    }
    pub fn redo(&mut self) {
        self.end_typing();
        if let Some(changes) = command::redo(&mut self.document, &mut self.history, self.page.id) {
            let database_change = changes.iter().any(is_database_change);
            self.apply_database_changes(&changes);
            self.persistence.record(changes);
            if database_change {
                let _ = self.persistence.force_flush();
            }
        }
    }
    fn apply_database_changes(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::DatabaseCreated(database) => {
                    if !self
                        .databases
                        .databases
                        .iter()
                        .any(|item| item.id == database.id)
                    {
                        self.databases.databases.push(database.clone());
                    }
                }
                Change::DatabaseDeleted { id } => {
                    self.databases
                        .databases
                        .retain(|database| database.id != *id);
                    self.databases
                        .properties
                        .retain(|property| property.db != *id);
                    self.databases.views.retain(|view| view.db != *id);
                }
                Change::PropertyAdded(property) => self.databases.properties.push(property.clone()),
                Change::PropertyDeleted { id } => self
                    .databases
                    .properties
                    .retain(|property| property.id != *id),
                Change::PropertyRenamed { id, name } => {
                    if let Some(property) = self
                        .databases
                        .properties
                        .iter_mut()
                        .find(|property| property.id == *id)
                    {
                        property.name = name.clone();
                    }
                }
                Change::PropertyKindSet { id, kind } => {
                    if let Some(property) = self
                        .databases
                        .properties
                        .iter_mut()
                        .find(|property| property.id == *id)
                    {
                        property.kind = *kind;
                    }
                }
                Change::PropertyOrdSet { id, ord } => {
                    if let Some(property) = self
                        .databases
                        .properties
                        .iter_mut()
                        .find(|property| property.id == *id)
                    {
                        property.ord = *ord;
                    }
                }
                Change::PropertyConfigSet { id, config } => {
                    if let Some(property) = self
                        .databases
                        .properties
                        .iter_mut()
                        .find(|property| property.id == *id)
                    {
                        property.config = config.clone();
                    }
                }
                Change::ViewAdded(view) => self.databases.views.push(view.clone()),
                Change::ViewDeleted { id } => self.databases.views.retain(|view| view.id != *id),
                Change::ViewRenamed { id, name } => {
                    if let Some(view) = self.databases.views.iter_mut().find(|view| view.id == *id)
                    {
                        view.name = name.clone();
                    }
                }
                Change::ViewLayoutSet { id, layout } => {
                    if let Some(view) = self.databases.views.iter_mut().find(|view| view.id == *id)
                    {
                        view.layout = *layout;
                    }
                }
                Change::ViewDefinitionSet { id, definition } => {
                    if let Some(view) = self.databases.views.iter_mut().find(|view| view.id == *id)
                    {
                        view.definition = definition.clone();
                    }
                }
                Change::ViewOrdSet { id, ord } => {
                    if let Some(view) = self.databases.views.iter_mut().find(|view| view.id == *id)
                    {
                        view.ord = *ord;
                    }
                }
                Change::DatabaseRenamed { id, name } => {
                    if let Some(database) = self
                        .databases
                        .databases
                        .iter_mut()
                        .find(|database| database.id == *id)
                    {
                        database.name = name.clone();
                    }
                }
                Change::DatabaseTemplateSet { id, template } => {
                    if let Some(database) = self
                        .databases
                        .databases
                        .iter_mut()
                        .find(|database| database.id == *id)
                    {
                        database.template = template.clone();
                    }
                }
                _ => {}
            }
        }
    }
}

fn open_report_notice(report: &OpenReport, current_path: &Path) -> Option<String> {
    let mut notices = Vec::new();
    if let Some(from) = &report.recovered_from {
        notices.push(format!(
            "数据库无法读取，已从备份恢复（{}）。最近一次备份后的修改可能丢失；损坏文件已保留为 .corrupt。",
            from.display()
        ));
    }
    if report.backup_failed {
        notices.push("无法写入本次启动备份；请检查数据库目录的磁盘空间和写入权限。".into());
    }
    if let Some(from) = &report.migrated_from {
        notices.push(format!(
            "数据库已从旧位置迁移：{}。当前数据位置为 {}。",
            from.display(),
            current_path.display()
        ));
    }
    (!notices.is_empty()).then(|| notices.join(" "))
}

fn is_database_change(change: &Change) -> bool {
    matches!(
        change,
        Change::DatabaseCreated(_)
            | Change::DatabaseRenamed { .. }
            | Change::DatabaseDeleted { .. }
            | Change::DatabaseTemplateSet { .. }
            | Change::BlockDbRefSet { .. }
            | Change::RecordCreated(_)
            | Change::RecordOrdSet { .. }
            | Change::RecordPageSet { .. }
            | Change::RecordDeleted { .. }
            | Change::CellSet { .. }
            | Change::PropertyAdded(_)
            | Change::PropertyDeleted { .. }
            | Change::PropertyRenamed { .. }
            | Change::PropertyKindSet { .. }
            | Change::PropertyOrdSet { .. }
            | Change::PropertyConfigSet { .. }
            | Change::ViewAdded(_)
            | Change::ViewDeleted { .. }
            | Change::ViewRenamed { .. }
            | Change::ViewLayoutSet { .. }
            | Change::ViewDefinitionSet { .. }
            | Change::ViewOrdSet { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use quire_core::core::database::CellValue;
    use quire_core::core::types::{Lang, MarkKind};

    #[test]
    fn startup_notice_surfaces_recovery_backup_and_migration_facts() {
        let path = PathBuf::from(r"C:\QuireGPUI\quire.db");
        assert_eq!(open_report_notice(&OpenReport::default(), &path), None);

        let report = OpenReport {
            recovered_from: Some(PathBuf::from(r"C:\QuireGPUI\quire.db.bak1")),
            migrated_from: Some(PathBuf::from(r"C:\old\appdata")),
            backup_failed: true,
        };
        let notice = open_report_notice(&report, &path).unwrap();
        assert!(notice.contains("quire.db.bak1"));
        assert!(notice.contains("修改可能丢失"));
        assert!(notice.contains("启动备份"));
        assert!(notice.contains(r"C:\old\appdata"));
        assert!(notice.contains(r"C:\QuireGPUI\quire.db"));
    }

    #[test]
    fn startup_restores_last_area_and_open_document_from_core_metadata() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-startup-area");
        let path = scratch.path().join("quire.db");
        let (expected_page, expected_title);
        {
            let mut session = Session::open(&path)?;
            expected_page = session.create_page(None);
            expected_title = session.page.title.clone();
            session.mark_document_area();
            session.persistence.force_flush()?;
            session.mark_home_area();
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        assert_eq!(reopened.startup_area, "organizer");
        assert_eq!(reopened.page.id, expected_page);
        assert_eq!(reopened.page.title, expected_title);

        reopened.mark_document_area();
        reopened.persistence.force_flush()?;
        drop(reopened);
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.startup_area, "docs");
        assert_eq!(reopened.page.id, expected_page);
        Ok(())
    }

    #[test]
    fn session_snapshots_after_a_flushed_change_when_the_interval_is_due() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-periodic-snapshot");
        let path = scratch.path().join("quire.db");
        let mut session = Session::open_with_snapshot_interval(&path, Some(0))?;
        let newest = quire_core::storage::backup::slot(&path, 1);
        std::fs::remove_file(&newest)?;

        session.set_page_title("Periodic backup probe".into());
        session.persistence.force_flush()?;

        assert!(
            newest.is_file(),
            "a durable edit should create a new backup"
        );
        assert!(session.persistence.take_snapshot_error().is_none());
        Ok(())
    }

    #[test]
    fn session_recovers_an_isolated_corrupt_database_and_exposes_notice() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-startup-recovery");
        let path = scratch.path().join("recover.db");
        {
            let mut session = Session::open(&path)?;
            session.set_page_title("Recovered content".into());
            session.persistence.force_flush()?;
        }

        let backup = quire_core::storage::backup::slot(&path, 1);
        std::fs::copy(&path, &backup)?;
        std::fs::write(&path, b"this is not a sqlite database")?;
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }

        let recovered = Session::open(&path)?;
        let notice = recovered.startup_notice.as_deref().unwrap();
        assert!(notice.contains("数据库无法读取，已从备份恢复"));
        assert!(notice.contains("修改可能丢失"));
        assert_eq!(recovered.page.title, "Recovered content");
        assert!(path.with_extension("db.corrupt").exists());
        Ok(())
    }

    #[test]
    fn reclaim_removes_orphans_and_preserves_page_cover_attachments() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-reclaim-attachments");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let png = include_bytes!("../vendor/gpui-0.2.2/examples/image/app-icon.png");

        let orphan_id = AttachmentId(session.next_attachment_id);
        session.next_attachment_id += 1;
        let orphan = session
            .attachment_store
            .import_bytes(orphan_id, "orphan", png)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        session
            .repo
            .apply(&[Change::AttachmentAdded(orphan.clone())])?;
        session
            .attachments
            .insert(orphan_id.as_u64(), orphan.clone());

        let cover_id = AttachmentId(session.next_attachment_id);
        let cover = session
            .attachment_store
            .import_bytes(cover_id, "cover", png)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        session.repo.apply(&[
            Change::AttachmentAdded(cover.clone()),
            Change::PageCoverSet {
                id: session.page.id,
                cover: Some(cover_id),
            },
        ])?;
        session.attachments.insert(cover_id.as_u64(), cover.clone());
        session
            .pages
            .iter_mut()
            .find(|page| page.id == session.page.id)
            .unwrap()
            .cover = Some(cover_id);
        session.page.cover = Some(cover_id);

        let version_id = AttachmentId(cover_id.as_u64() + 1);
        let version_attachment = session
            .attachment_store
            .import_bytes(version_id, "version", png)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let clipboard_id = AttachmentId(version_id.as_u64() + 1);
        let clipboard_attachment = session
            .attachment_store
            .import_bytes(clipboard_id, "clipboard", png)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        session.repo.apply(&[
            Change::AttachmentAdded(version_attachment.clone()),
            Change::AttachmentAdded(clipboard_attachment.clone()),
            Change::MetaSet {
                key: quire_core::storage::versions::files_key(session.page.id.0 as i64, 42),
                value: version_id.as_u64().to_string(),
            },
        ])?;
        session
            .attachments
            .insert(version_id.as_u64(), version_attachment.clone());
        session
            .attachments
            .insert(clipboard_id.as_u64(), clipboard_attachment.clone());
        let mut copied_block = session.blocks()[0].clone();
        copied_block.attachment = Some(clipboard_id);

        let notice = session.reclaim_attachments(Some(&[copied_block]))?;
        assert!(notice.contains("已移除 1 个未使用的附件"));
        assert!(!session.attachment_store.stored_path(&orphan).exists());
        assert!(session.attachment_store.stored_path(&cover).exists());
        assert!(
            session
                .attachment_store
                .stored_path(&version_attachment)
                .exists()
        );
        assert!(
            session
                .attachment_store
                .stored_path(&clipboard_attachment)
                .exists()
        );
        let remaining: BTreeSet<_> = session
            .repo
            .load_attachments()?
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert!(!remaining.contains(&orphan_id));
        assert!(remaining.contains(&cover_id));
        assert!(remaining.contains(&version_id));
        assert!(remaining.contains(&clipboard_id));
        Ok(())
    }

    #[test]
    fn sync_preferences_and_peer_cleanup_are_persisted() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-preferences");
        let path = scratch.path().join("sync.db");
        let mut session = Session::open(&path)?;
        assert_eq!(session.sync_config(), (true, 10));
        let default_name = session.sync_self_info().name;
        assert!(!session.sync_set_device_name("  "));
        assert!(session.sync_set_device_name("  Study PC  "));
        assert!(!session.sync_set_device_name("Study PC"));
        session.sync_set_auto(false);
        session.sync_set_interval(5);
        assert_eq!(session.sync_config(), (false, 10));

        let now = quire_core::services::sync::engine::now_unix();
        let peers = vec![
            quire_core::services::sync::engine::PeerRecord {
                id: "online".into(),
                name: "Online".into(),
                kind: "windows".into(),
                ip: "127.0.0.1".into(),
                port: quire_core::services::sync::SYNC_PORT,
                paired: true,
                last_seen: now,
                last_sync: String::new(),
            },
            quire_core::services::sync::engine::PeerRecord {
                id: "offline".into(),
                name: "Offline".into(),
                kind: "windows".into(),
                ip: "127.0.0.2".into(),
                port: quire_core::services::sync::SYNC_PORT,
                paired: true,
                last_seen: now.saturating_sub(3600),
                last_sync: String::new(),
            },
            quire_core::services::sync::engine::PeerRecord {
                id: "stale".into(),
                name: "Stale".into(),
                kind: "windows".into(),
                ip: "127.0.0.3".into(),
                port: quire_core::services::sync::SYNC_PORT,
                paired: true,
                last_seen: now.saturating_sub(31 * 24 * 3600),
                last_sync: String::new(),
            },
        ];
        session.set_setting("sync.peers", serde_json::to_string(&peers)?);
        session.sync_log_push("Offline", false, "connection timed out");
        assert_eq!(session.sync_log().len(), 1);
        let stale = session.sync_prune_stale_peers(30 * 24 * 3600);
        assert_eq!(
            stale
                .iter()
                .map(|peer| peer.id.as_str())
                .collect::<Vec<_>>(),
            ["stale"]
        );
        let removed = session.sync_retire_offline_peers(15);
        assert_eq!(
            removed
                .iter()
                .map(|peer| peer.id.as_str())
                .collect::<Vec<_>>(),
            ["offline"]
        );
        assert_eq!(
            session
                .sync_peers()
                .iter()
                .map(|peer| peer.id.as_str())
                .collect::<Vec<_>>(),
            ["online"]
        );
        session.sync_log_clear();
        assert!(session.sync_log().is_empty());
        session.persistence.force_flush()?;
        drop(session);

        let mut reopened = Session::open(&path)?;
        assert_eq!(reopened.sync_config(), (false, 10));
        assert_eq!(reopened.sync_self_info().name, "Study PC");
        assert_ne!(reopened.sync_self_info().name, default_name);
        assert_eq!(reopened.sync_peers().len(), 1);
        assert!(reopened.sync_log().is_empty());
        Ok(())
    }

    /// This machine is not a peer. A `Discovered`/`Paired` job carrying our
    /// own id must not enter the book; a row an older build already wrote is
    /// filtered on every read and removed by the startup repair. Without
    /// this the desktop dialled itself once a minute — a successful round
    /// that refreshed its own `last_seen` through ApplyRemote, forever.
    #[test]
    fn the_book_never_holds_this_device() -> Result<()> {
        use quire_core::services::sync::engine::PeerRecord;

        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-self");
        let mut session = Session::open(&scratch.path().join("sync.db"))?;
        let me = session.sync_self_info();
        session.sync_note_device(&me.id, &me.name, &me.kind, "127.0.0.1", 5878, Some(true));
        assert!(
            session.sync_peers().is_empty(),
            "our own sighting is not a row"
        );

        let row = |id: &str, ip: &str| PeerRecord {
            id: id.into(),
            name: id.into(),
            kind: "windows".into(),
            ip: ip.into(),
            port: 5878,
            paired: true,
            last_seen: quire_core::services::sync::engine::now_unix(),
            last_sync: String::new(),
        };
        let book = vec![row(&me.id, "127.0.0.1"), row("phone", "127.0.0.2")];
        session.set_setting("sync.peers", serde_json::to_string(&book)?);
        assert_eq!(session.sync_peers().len(), 1, "reads filter the self row");

        session.sync_repair_book(&me.id);
        let raw: Vec<PeerRecord> =
            serde_json::from_str(session.setting("sync.peers").unwrap_or_default())?;
        assert_eq!(raw.len(), 1);
        assert_eq!(raw[0].id, "phone");
        Ok(())
    }

    /// The book is also the settings page's device list, so the write path
    /// keeps it small: one row per address (a reinstall mints a new id and
    /// used to leave the old generation squatting in the list), capped to the
    /// freshest [`SYNC_PEER_BOOK_CAP`] rows. A hand-entered row has no
    /// address to dedupe on and survives untouched.
    #[test]
    fn the_book_stays_one_row_per_address_and_capped() -> Result<()> {
        use quire_core::services::sync::engine::PeerRecord;

        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-book-cap");
        let mut session = Session::open(&scratch.path().join("sync.db"))?;
        let now = quire_core::services::sync::engine::now_unix();
        let row = |id: &str, ip: &str, seen: u64| PeerRecord {
            id: id.into(),
            name: "Study PC".into(),
            kind: "windows".into(),
            ip: ip.into(),
            port: 5878,
            paired: true,
            last_seen: seen,
            last_sync: String::new(),
        };
        // Two generations of one desktop on one address, a phone on another,
        // and two hand-entered rows without an address at all.
        let book = vec![
            row("desktop-old", "192.0.2.10", now - 500),
            row("phone", "192.0.2.11", now - 10),
            row("desktop-new", "192.0.2.10", now),
            row("hand-a", "", 0),
            row("hand-b", "", 0),
        ];
        session.sync_peers_save(book);
        assert_eq!(
            session
                .sync_peers()
                .iter()
                .map(|peer| peer.id.as_str())
                .collect::<Vec<_>>(),
            ["desktop-new", "phone", "hand-a", "hand-b"],
            "one row per address, freshest first; hand-entered rows survive"
        );

        let flood: Vec<PeerRecord> = (0..SYNC_PEER_BOOK_CAP + 10)
            .map(|index| {
                row(
                    &format!("gen-{index:03}"),
                    &format!("192.0.2.{index}"),
                    now + index as u64,
                )
            })
            .collect();
        session.sync_peers_save(flood);
        let kept = session.sync_peers();
        assert_eq!(
            kept.len(),
            SYNC_PEER_BOOK_CAP,
            "the book never grows past its cap"
        );
        assert!(
            !kept.iter().any(|peer| peer.id == "gen-000"),
            "the oldest rows leave first"
        );
        assert!(
            kept.iter()
                .any(|peer| peer.id == format!("gen-{:03}", SYNC_PEER_BOOK_CAP + 9)),
            "the freshest rows stay"
        );
        Ok(())
    }

    #[test]
    fn sync_export_carries_pages_blocks_database_rows_and_organizer() -> Result<()> {
        use quire_core::core::board::BoardShape;
        use quire_core::core::database::{CellValue, PropertyKind};

        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-export");
        let mut session = Session::open(&scratch.path().join("sync.db"))?;
        let board_owner = session.create_board_page(None);
        let board_target = session.create_page(None);
        let board_uuid = session
            .boards
            .board_for_page(board_owner)
            .unwrap()
            .uuid
            .clone();
        assert!(session.board_add_node(&board_uuid, board_target, BoardShape::Diamond));
        let note = session.create_note();
        session.update_note_editor(note, "sync note".into(), "body".into(), vec![]);
        let task = session.create_task("sync task".into());
        let block = session.blocks()[0].id;
        let database = session
            .make_database(block, "Sync database".into())
            .unwrap();
        let files = session
            .add_database_property(block, "Files".into(), PropertyKind::Files)
            .unwrap();
        let record = session.add_database_record(block).unwrap();
        let attachment_path = scratch.path().join("sync-attachment.bin");
        std::fs::write(&attachment_path, b"database file attachment")?;
        assert!(session.import_database_files(block, record, files, &[attachment_path])?);
        let snapshot = session.sync_export()?;
        assert!(!snapshot.device_id.is_empty());
        assert_eq!(
            snapshot.pages.len(),
            session.pages.iter().filter(|page| !page.template).count()
        );
        assert_eq!(
            session.templates().len(),
            quire_core::core::template::PRESETS.len()
        );
        assert!(snapshot.blocks.iter().any(|row| row.id == block.0));
        let database = snapshot
            .databases
            .iter()
            .find(|row| row.id == database.0)
            .unwrap();
        assert!(database.records.iter().any(|row| row.id == record.0));
        assert!(snapshot.notes.iter().any(|row| row.id == note.0));
        assert!(snapshot.tasks.iter().any(|row| row.id == task.0));
        assert!(
            snapshot
                .boards
                .iter()
                .any(|row| row.page == board_owner.0 && row.uuid == board_uuid)
        );
        assert!(snapshot.board_nodes.iter().any(|row| {
            row.page == board_target.0 && row.shape == "diamond" && row.board == board_uuid
        }));
        let attachment_id = match session.repo.cell(record, files)? {
            CellValue::Items(ids) if ids.len() == 1 => ids[0].parse::<u64>().unwrap(),
            value => panic!("unexpected files cell: {value:?}"),
        };
        assert!(
            snapshot
                .attachments
                .iter()
                .any(|row| row.id == attachment_id)
        );
        Ok(())
    }

    #[test]
    fn built_in_templates_seed_once_and_insert_as_one_undoable_copy() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-templates");
        let path = scratch.path().join("templates.db");
        let deleted_template;
        {
            let mut session = Session::open(&path)?;
            let templates = session.templates();
            assert_eq!(templates.len(), quire_core::core::template::PRESETS.len());
            let meeting = templates
                .iter()
                .find(|page| page.title == "Meeting notes")
                .unwrap();
            let source_blocks = session.document.page_blocks(meeting.id).to_vec();
            let empty = session.blocks()[0].id;
            let inserted = session.insert_template(meeting.id, Some(empty)).unwrap();
            assert_eq!(session.blocks().len(), source_blocks.len());
            assert_eq!(session.blocks()[0].id, inserted);
            assert_eq!(session.blocks()[0].text, source_blocks[0].text);
            assert!(
                session
                    .blocks()
                    .iter()
                    .all(|block| block.id != source_blocks[0].id)
            );
            session.undo();
            assert_eq!(session.blocks().len(), 1);
            assert_eq!(session.blocks()[0].id, empty);
            assert_eq!(session.blocks()[0].text, "");
            session.redo();
            assert_eq!(session.blocks().len(), source_blocks.len());

            let custom_id = session
                .save_page_as_template("Custom draft".into())
                .unwrap();
            let custom = session
                .pages
                .iter()
                .find(|page| page.id == custom_id)
                .unwrap();
            assert!(custom.template);
            assert_eq!(custom.title, "Custom draft");
            assert_eq!(
                session.document.page_blocks(custom_id)[0].text,
                session.blocks()[0].text
            );
            assert_ne!(session.document.page_blocks(custom_id)[0].id, inserted);

            let imported_id = session
                .import_markdown_as_template("Imported markdown".into(), "## Imported\n\n- ")
                .unwrap();
            assert!(session.pages.iter().any(|page| {
                page.id == imported_id && page.template && page.title == "Imported markdown"
            }));
            assert!(
                session
                    .document
                    .page_blocks(imported_id)
                    .iter()
                    .any(|block| block.kind == BlockKind::Bullet && block.text.is_empty())
            );

            let new_page = session
                .create_page_from_template(custom_id, Some("From custom".into()))
                .unwrap();
            assert!(!session.page.template);
            assert_eq!(session.page.id, new_page);
            assert_eq!(session.page.title, "From custom");
            assert_eq!(
                session.blocks()[0].text,
                session.document.page_blocks(custom_id)[0].text
            );
            deleted_template = templates[0].id;
            session.delete_template(deleted_template);
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.templates().len(),
            quire_core::core::template::PRESETS.len() + 1
        );
        assert!(
            reopened
                .templates()
                .iter()
                .all(|page| page.id != deleted_template)
        );
        assert!(
            reopened
                .pages
                .iter()
                .any(|page| page.title == "From custom")
        );
        Ok(())
    }

    #[test]
    fn sync_merge_applies_remote_organizer_changes_and_persists_shadow() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-merge");
        let path = scratch.path().join("sync.db");
        let mut session = Session::open(&path)?;
        let template_ids = session
            .templates()
            .iter()
            .map(|page| page.id)
            .collect::<HashSet<_>>();
        let note_id = session.create_note();
        session.update_note_editor(note_id, "Local title".into(), "body".into(), vec![]);
        let mut remote = session.sync_export()?;
        remote.device_id = "remote-device".into();
        remote.device = "Remote".into();
        let remote_note = remote
            .notes
            .iter_mut()
            .find(|note| note.id == note_id.0)
            .unwrap();
        remote_note.title = "Remote title".into();
        remote_note.edited += 1;
        remote_note.rev = "9999999999999-remote-device".into();
        let mut extra_page = remote.pages[0].clone();
        extra_page.id = 999;
        extra_page.title = "Remote page".into();
        extra_page.parent = None;
        remote.pages.push(extra_page);
        let mut extra_block = remote.blocks[0].clone();
        extra_block.id = 999;
        extra_block.page = 999;
        extra_block.parent = None;
        extra_block.text = "remote page content".into();
        remote.blocks.push(extra_block);
        let peer = quire_core::services::sync::engine::PeerRecord {
            id: remote.device_id.clone(),
            name: remote.device.clone(),
            kind: "windows".into(),
            ip: "127.0.0.1".into(),
            port: quire_core::services::sync::SYNC_PORT,
            paired: true,
            last_seen: 0,
            last_sync: String::new(),
        };
        let answer = session.sync_apply_remote(&remote, &[], &peer)?;
        assert!(template_ids.iter().all(|id| {
            session
                .pages
                .iter()
                .any(|page| page.id == *id && page.template)
        }));
        assert_eq!(
            session.organizer.note(note_id).unwrap().title,
            "Remote title"
        );
        assert!(
            session
                .pages
                .iter()
                .any(|page| page.id.0 == 999 && page.title == "Remote page")
        );
        assert!(
            session
                .document
                .page_blocks(quire_core::core::types::PageId(999))
                .iter()
                .any(|block| block.text == "remote page content")
        );
        assert_eq!(answer.device_id, session.sync_self_info().id);
        assert!(session.setting("sync.shadow.remote-device").is_some());
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.organizer.note(note_id).unwrap().title,
            "Remote title"
        );
        assert!(reopened.pages.iter().any(|page| page.id.0 == 999));
        assert!(template_ids.iter().all(|id| {
            reopened
                .pages
                .iter()
                .any(|page| page.id == *id && page.template)
        }));
        Ok(())
    }

    #[test]
    fn sync_merge_applies_a_newer_remote_board_node_and_reloads_the_catalog() -> Result<()> {
        use quire_core::core::board::BoardShape;

        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-board");
        let path = scratch.path().join("sync.db");
        let mut session = Session::open(&path)?;
        let owner = session.create_board_page(None);
        let target = session.create_page(None);
        let board = session.boards.board_for_page(owner).unwrap().uuid.clone();
        assert!(session.board_add_node(&board, target, BoardShape::Rectangle));
        let mut remote = session.sync_export()?;
        remote.device_id = "remote-board-device".into();
        remote.device = "Remote board".into();
        let node = remote
            .board_nodes
            .iter_mut()
            .find(|node| node.page == target.0)
            .unwrap();
        node.shape = "circle".into();
        node.rev = "9999999999999-remote-board-device".into();
        let peer = quire_core::services::sync::engine::PeerRecord {
            id: remote.device_id.clone(),
            name: remote.device.clone(),
            kind: "android".into(),
            ip: "127.0.0.1".into(),
            port: quire_core::services::sync::SYNC_PORT,
            paired: true,
            last_seen: 0,
            last_sync: String::new(),
        };

        session.sync_apply_remote(&remote, &[], &peer)?;
        assert_eq!(
            session
                .boards
                .board_for_page(owner)
                .unwrap()
                .nodes
                .iter()
                .find(|node| node.page == target)
                .unwrap()
                .shape,
            BoardShape::Circle
        );
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened
                .boards
                .board_for_page(owner)
                .unwrap()
                .nodes
                .iter()
                .find(|node| node.page == target)
                .unwrap()
                .shape,
            BoardShape::Circle,
            "the merged board must be written through replace_all and reloaded"
        );
        Ok(())
    }

    #[test]
    fn a_page_the_shadow_reads_as_deleted_takes_its_blocks_with_it() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-page-drop-cascade");
        let path = scratch.path().join("cascade.db");
        let mut session = Session::open(&path)?;
        let local = session.sync_export()?;
        // The last agreement held a page this library no longer has, plus one
        // block on it. The peer kept both unchanged, and minted a second block
        // on the page after the agreement — that new block is the one a
        // two-collection merge takes back while dropping its page.
        let mut shadow = local.clone();
        let mut dropped = local.pages[0].clone();
        dropped.id = 500;
        dropped.parent = None;
        dropped.title = "dropped by this side".into();
        shadow.pages.push(dropped);
        let mut old_block = local.blocks[0].clone();
        old_block.id = 501;
        old_block.page = 500;
        old_block.parent = None;
        shadow.blocks.push(old_block.clone());
        let mut remote = shadow.clone();
        remote.device_id = "remote-device".into();
        remote.device = "Remote".into();
        let mut new_block = old_block;
        new_block.id = 502;
        new_block.text = "minted after the agreement".into();
        remote.blocks.push(new_block);
        session.set_setting("sync.shadow.remote-device", shadow.to_json());
        let peer = quire_core::services::sync::engine::PeerRecord {
            id: "remote-device".into(),
            name: "Remote".into(),
            kind: "windows".into(),
            ip: "127.0.0.1".into(),
            port: quire_core::services::sync::SYNC_PORT,
            paired: true,
            last_seen: 0,
            last_sync: String::new(),
        };
        // `replace_all` would reject the orphan at commit (FOREIGN KEY) and the
        // session would stay unsavable; the cascade must drop it first.
        session.sync_apply_remote(&remote, &[], &peer)?;
        assert!(!session.pages.iter().any(|page| page.id.0 == 500));
        assert!(
            !session
                .document
                .all_blocks()
                .any(|block| block.page.0 == 500)
        );
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert!(!reopened.pages.iter().any(|page| page.id.0 == 500));
        assert!(
            !reopened
                .document
                .all_blocks()
                .any(|block| block.page.0 == 500)
        );
        Ok(())
    }

    #[test]
    fn a_peer_that_sends_its_seed_templates_does_not_collide_with_ours() -> Result<()> {
        use quire_core::services::sync::model::SPage;
        let scratch = quire_core::testing::ScratchDir::new("gpui-sync-remote-templates");
        let path = scratch.path().join("templates.db");
        let mut session = Session::open(&path)?;
        let seeds = session.pages.iter().filter(|page| page.template).count();
        assert!(seeds > 0);
        let template = session
            .pages
            .iter()
            .find(|page| page.template)
            .cloned()
            .unwrap();
        let mut remote = session.sync_export()?;
        remote.device_id = "remote-device".into();
        remote.device = "Remote".into();
        // The phone exports its seeds with every snapshot, under the same ids
        // this library keeps as its own seed rows; the local export never shows
        // them, so without the door filter `replace_all` inserts them twice.
        remote.pages.push(SPage::from(&template));
        remote.pages.push(SPage {
            id: 600,
            kind: "doc".to_owned(),
            title: "arrived from the phone".into(),
            parent: None,
            ord: 0,
            favorite: false,
            expanded: false,
            font: String::new(),
            full_width: false,
            small_text: false,
            icon: String::new(),
            cover: None,
            locked: false,
            template: false,
        });
        let peer = quire_core::services::sync::engine::PeerRecord {
            id: "remote-device".into(),
            name: "Remote".into(),
            kind: "android".into(),
            ip: "127.0.0.1".into(),
            port: quire_core::services::sync::SYNC_PORT,
            paired: true,
            last_seen: 0,
            last_sync: String::new(),
        };
        session.sync_apply_remote(&remote, &[], &peer)?;
        assert!(
            session
                .pages
                .iter()
                .any(|page| page.id.0 == 600 && !page.template)
        );
        assert_eq!(
            session.pages.iter().filter(|page| page.template).count(),
            seeds
        );
        let ids: Vec<u64> = session.pages.iter().map(|page| page.id.0).collect();
        let unique: std::collections::HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "one id reached memory twice");
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.pages.iter().filter(|page| page.template).count(),
            seeds
        );
        assert!(reopened.pages.iter().any(|page| page.id.0 == 600));
        Ok(())
    }

    #[test]
    fn undoing_a_formula_config_flushes_before_reopening() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-formula-undo-flush");
        let path = scratch.path().join("test.db");
        let formula_id;
        {
            let mut session = Session::open(&path)?;
            let block = session.blocks()[0].id;
            session
                .make_database(block, "公式撤销".into())
                .expect("database created");
            formula_id = session
                .add_database_property(
                    block,
                    "计算".into(),
                    quire_core::core::database::PropertyKind::Text,
                )
                .expect("property created");
            assert!(session.set_database_property_kind(
                block,
                formula_id,
                quire_core::core::database::PropertyKind::Formula,
            )?);
            assert!(session.set_database_formula(block, formula_id, "1 + 2")?);
            session.undo();
            assert!(
                quire_core::core::database_formula::config_formula(
                    &session
                        .databases
                        .properties
                        .iter()
                        .find(|property| property.id == formula_id)
                        .unwrap()
                        .config
                )
                .is_none()
            );
        }
        let reopened = Session::open(&path)?;
        let property = reopened
            .databases
            .properties
            .iter()
            .find(|property| property.id == formula_id)
            .unwrap();
        assert!(quire_core::core::database_formula::config_formula(&property.config).is_none());
        Ok(())
    }

    #[test]
    fn database_view_layout_is_undoable_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-database-view-layout");
        let path = scratch.path().join("test.db");
        let (block, db, view_id);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            db = session
                .make_database(block, "布局测试".into())
                .expect("database created");
            view_id = session.databases.views_of(db).next().unwrap().id;
            assert!(session.set_database_view_layout(block, view_id, ViewLayout::List,)?);
            assert_eq!(
                session.databases.views_of(db).next().unwrap().layout,
                ViewLayout::List
            );
            session.undo();
            assert_eq!(
                session.databases.views_of(db).next().unwrap().layout,
                ViewLayout::Table
            );
            session.redo();
        }
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.databases.views_of(db).next().unwrap().layout,
            ViewLayout::List
        );
        Ok(())
    }

    #[test]
    fn multiselect_options_and_values_are_undoable_and_persist() -> Result<()> {
        use quire_core::core::database::{CellValue, PropertyKind};

        let scratch = quire_core::testing::ScratchDir::new("gpui-database-multiselect");
        let path = scratch.path().join("test.db");
        let (block, db, property, record);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            db = session
                .make_database(block, "多选测试".into())
                .expect("database created");
            property = session
                .add_database_property(block, "标签".into(), PropertyKind::MultiSelect)
                .expect("property created");
            assert!(session.add_database_property_option(block, property, "进行中")?);
            assert!(session.add_database_property_option(block, property, "已完成")?);
            assert!(!session.add_database_property_option(block, property, "进行中")?);
            record = session.add_database_record(block).expect("record created");

            assert!(session.set_database_cell_many(
                block,
                record,
                property,
                &["进行中".into(), "已完成".into()]
            )?);
            let expected = quire_core::core::database_property::PropertyOptions::from_config(
                &session
                    .databases
                    .properties
                    .iter()
                    .find(|definition| definition.id == property)
                    .unwrap()
                    .config,
            );
            assert_eq!(
                session.repo.cell(record, property)?,
                CellValue::Items(
                    expected
                        .iter()
                        .map(|option| option.id.to_string())
                        .collect()
                )
            );
            session.undo();
            assert_eq!(session.repo.cell(record, property)?, CellValue::Empty);
            session.redo();
        }

        let reopened = Session::open(&path)?;
        let definition = reopened
            .databases
            .properties
            .iter()
            .find(|definition| definition.id == property)
            .unwrap();
        assert_eq!(definition.db, db);
        assert_eq!(definition.kind, PropertyKind::MultiSelect);
        assert_eq!(
            quire_core::core::database_property::PropertyOptions::from_config(&definition.config)
                .iter()
                .map(|option| option.name.as_str())
                .collect::<Vec<_>>(),
            vec!["进行中", "已完成"]
        );
        let values =
            quire_core::core::database_property::PropertyOptions::from_config(&definition.config);
        assert_eq!(
            reopened.repo.cell(record, property)?,
            CellValue::Items(values.iter().map(|option| option.id.to_string()).collect())
        );
        Ok(())
    }

    #[test]
    fn select_option_cell_writes_and_undoes_option_id() -> Result<()> {
        use quire_core::core::database::PropertyKind;

        let scratch = quire_core::testing::ScratchDir::new("gpui-database-select-option");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let block = session.blocks()[0].id;
        let db = session
            .make_database(block, "单选测试".into())
            .expect("database created");
        let property = session
            .add_database_property(block, "状态".into(), PropertyKind::Select)
            .expect("property created");
        session.add_database_property_option(block, property, "进行中")?;
        let record = session.add_database_record(block).expect("record created");
        let option_id = quire_core::core::database_property::PropertyOptions::from_config(
            &session
                .databases
                .properties
                .iter()
                .find(|definition| definition.id == property)
                .unwrap()
                .config,
        )
        .iter()
        .next()
        .unwrap()
        .id
        .0;
        assert!(session.set_database_property_option_cell(
            block,
            record,
            property,
            Some(option_id)
        )?);
        assert_eq!(
            session.repo.cell(record, property)?,
            quire_core::core::database::CellValue::Text(option_id.to_string())
        );
        session.undo();
        assert_eq!(
            session.repo.cell(record, property)?,
            quire_core::core::database::CellValue::Empty
        );
        assert!(session.set_database_property_option_cell(
            block,
            record,
            property,
            Some(option_id)
        )?);
        assert_eq!(session.databases.database(db).unwrap().id, db);
        Ok(())
    }

    #[test]
    fn database_property_format_is_undoable_and_persists() -> Result<()> {
        use quire_core::core::database::PropertyKind;

        let scratch = quire_core::testing::ScratchDir::new("gpui-database-format");
        let path = scratch.path().join("test.db");
        let (block, property);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            session
                .make_database(block, "格式测试".into())
                .expect("database created");
            property = session
                .add_database_property(block, "完成度".into(), PropertyKind::Number)
                .expect("property created");
            assert!(session.set_database_property_format(block, property, "percent")?);
            assert_eq!(
                quire_core::core::database_property::NumberFormat::from_config(
                    &session
                        .databases
                        .properties
                        .iter()
                        .find(|candidate| candidate.id == property)
                        .unwrap()
                        .config
                ),
                quire_core::core::database_property::NumberFormat::Percent
            );
            session.undo();
            assert_eq!(
                quire_core::core::database_property::NumberFormat::from_config(
                    &session
                        .databases
                        .properties
                        .iter()
                        .find(|candidate| candidate.id == property)
                        .unwrap()
                        .config
                ),
                quire_core::core::database_property::NumberFormat::Plain
            );
            session.redo();
        }
        let mut reopened = Session::open(&path)?;
        let definition = reopened
            .databases
            .properties
            .iter()
            .find(|candidate| candidate.id == property)
            .unwrap();
        assert_eq!(
            quire_core::core::database_property::NumberFormat::from_config(&definition.config),
            quire_core::core::database_property::NumberFormat::Percent
        );
        assert!(
            reopened
                .set_database_property_format(block, property, "date")
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn one_way_relation_config_and_cells_are_undoable_and_persist() -> Result<()> {
        use quire_core::core::database::{CellValue, PropertyKind};

        let scratch = quire_core::testing::ScratchDir::new("gpui-database-relation");
        let path = scratch.path().join("test.db");
        let (block, db, property, source, target);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            db = session
                .make_database(block, "关系测试".into())
                .expect("database created");
            property = session
                .add_database_property(block, "相关记录".into(), PropertyKind::Relation)
                .expect("property created");
            assert!(session.set_database_relation_target(block, property, Some(db))?);
            source = session.add_database_record(block).expect("source created");
            target = session.add_database_record(block).expect("target created");
            assert!(session.set_database_relation_cell(block, source, property, &[target])?);
            assert_eq!(
                session.repo.cell(source, property)?,
                CellValue::Items(vec![target.0.to_string()])
            );
            session.undo();
            assert_eq!(session.repo.cell(source, property)?, CellValue::Empty);
            session.redo();
            assert!(session.set_database_relation_cell(block, source, property, &[])?);
            assert_eq!(session.repo.cell(source, property)?, CellValue::Empty);
            session.undo();
        }
        let reopened = Session::open(&path)?;
        let definition = reopened
            .databases
            .properties
            .iter()
            .find(|definition| definition.id == property)
            .unwrap();
        assert_eq!(
            quire_core::core::database_relation::config_relation(&definition.config).target,
            Some(db)
        );
        assert_eq!(
            reopened.repo.cell(source, property)?,
            CellValue::Items(vec![target.0.to_string()])
        );
        Ok(())
    }

    #[test]
    fn paired_relation_updates_both_cells_and_undoes_atomically() -> Result<()> {
        use quire_core::core::database::{CellValue, PropertyKind};
        let scratch = quire_core::testing::ScratchDir::new("gpui-paired-relation");
        let path = scratch.path().join("test.db");
        let (block, db, forward, reverse, left, right);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            db = session
                .make_database(block, "双向关系".into())
                .expect("database");
            forward = session
                .add_database_property(block, "父项".into(), PropertyKind::Relation)
                .expect("forward");
            reverse = session
                .add_database_property(block, "子项".into(), PropertyKind::Relation)
                .expect("reverse");
            session.set_database_relation_target(block, forward, Some(db))?;
            session.set_database_relation_target(block, reverse, Some(db))?;
            assert!(session.set_database_relation_mirror(block, forward, reverse)?);
            left = session.add_database_record(block).expect("left");
            right = session.add_database_record(block).expect("right");
            assert!(session.set_database_relation_cell(block, left, forward, &[right])?);
            assert_eq!(
                session.repo.cell(right, reverse)?,
                CellValue::Items(vec![left.0.to_string()])
            );
            session.undo();
            assert_eq!(session.repo.cell(left, forward)?, CellValue::Empty);
            assert_eq!(session.repo.cell(right, reverse)?, CellValue::Empty);
            session.redo();
            assert!(session.set_database_relation_cell(block, left, forward, &[])?);
            assert_eq!(session.repo.cell(right, reverse)?, CellValue::Empty);
            session.undo();
        }
        let reopened = Session::open(&path)?;
        let config = quire_core::core::database_relation::config_relation(
            &reopened
                .databases
                .properties
                .iter()
                .find(|p| p.id == forward)
                .unwrap()
                .config,
        );
        assert_eq!(config.mirror, Some(reverse));
        assert_eq!(
            reopened.repo.cell(right, reverse)?,
            CellValue::Items(vec![left.0.to_string()])
        );
        Ok(())
    }

    #[test]
    fn database_file_import_is_undoable_and_survives_reopen() -> Result<()> {
        use quire_core::core::database::{CellValue, PropertyKind};
        let scratch = quire_core::testing::ScratchDir::new("gpui-database-file");
        let path = scratch.path().join("test.db");
        let source_file = scratch.path().join("readme.txt");
        let second_file = scratch.path().join("notes.pdf");
        std::fs::write(&source_file, "file column attachment")?;
        std::fs::write(&second_file, "second attachment")?;
        let (block, property, record, attachment_ids);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            session
                .make_database(block, "文件列".into())
                .expect("database");
            property = session
                .add_database_property(block, "附件".into(), PropertyKind::Files)
                .expect("files property");
            record = session.add_database_record(block).expect("record");
            assert!(session.import_database_files(
                block,
                record,
                property,
                &[source_file.clone(), second_file.clone()]
            )?);
            let ids = match session.repo.cell(record, property)? {
                CellValue::Items(ids) => ids,
                value => panic!("unexpected value: {value:?}"),
            };
            attachment_ids = ids
                .iter()
                .map(|id| id.parse::<u64>().expect("attachment id"))
                .collect::<Vec<_>>();
            assert_eq!(attachment_ids.len(), 2);
            assert_eq!(session.attachments[&attachment_ids[0]].name, "readme.txt");
            assert_eq!(session.attachments[&attachment_ids[1]].name, "notes.pdf");
            session.undo();
            assert_eq!(session.repo.cell(record, property)?, CellValue::Empty);
            session.redo();
            assert!(session.set_database_cell_many(
                block,
                record,
                property,
                &[attachment_ids[1].to_string()]
            )?);
            assert_eq!(
                session.repo.cell(record, property)?,
                CellValue::Items(vec![attachment_ids[1].to_string()])
            );
            session.undo();
            assert!(session.set_database_cell_many(block, record, property, &[])?);
            assert_eq!(session.repo.cell(record, property)?, CellValue::Empty);
            session.undo();
        }
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.repo.cell(record, property)?,
            CellValue::Items(attachment_ids.iter().map(u64::to_string).collect())
        );
        for (id, name) in attachment_ids.iter().zip(["readme.txt", "notes.pdf"]) {
            assert_eq!(reopened.attachments[id].name, name);
            assert!(
                reopened
                    .attachment_path(quire_core::core::types::AttachmentId(*id))
                    .unwrap()
                    .exists()
            );
        }
        Ok(())
    }

    #[test]
    fn unicode_typing_split_merge_undo_and_reopen_use_real_core_and_sqlite() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-roundtrip");
        let path = scratch.path().join("test.db");
        {
            let mut s = Session::open(&path)?;
            let id = s.blocks()[0].id;
            s.replace(id, "中文🦀".into(), false);
            s.replace(id, "中文🦀第一段".into(), false);
            s.undo();
            assert_eq!(s.blocks()[0].text, "");
            s.redo();
            assert_eq!(s.blocks()[0].text, "中文🦀第一段");
            s.execute(Command::SplitBlock {
                id,
                caret: "中文🦀".len(),
            });
            assert_eq!(s.blocks().len(), 2);
            let second = s.blocks()[1].id;
            s.execute(Command::MergeBackward { id: second });
            assert_eq!(s.blocks()[0].text, "中文🦀第一段");
            s.undo();
            assert_eq!(s.blocks().len(), 2);
            s.persistence.force_flush()?;
        }
        let s = Session::open(&path)?;
        assert_eq!(s.blocks()[0].text, "中文🦀");
        assert_eq!(s.blocks()[1].text, "第一段");
        assert_ne!(s.blocks()[0].id, s.blocks()[1].id);
        Ok(())
    }

    #[test]
    fn replacing_a_cross_block_range_is_one_undo_step_and_reopens() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-range-replace");
        let path = scratch.path().join("test.db");
        let first;
        {
            let mut session = Session::open(&path)?;
            first = session.blocks()[0].id;
            session.replace(first, "alpha".into(), true);
            session.execute(Command::AppendBlock {
                kind: BlockKind::Paragraph,
                text: "bravo".into(),
            });
            let second = session.blocks()[1].id;
            let (block, caret) = session
                .replace_document_range(first, 2, second, 3, "")
                .expect("range replacement");
            assert_eq!(block, first);
            assert_eq!(caret, 2);
            assert_eq!(session.blocks().len(), 1);
            assert_eq!(session.blocks()[0].text, "alvo");
            session.undo();
            assert_eq!(session.blocks().len(), 2);
            assert_eq!(session.blocks()[0].text, "alpha");
            assert_eq!(session.blocks()[1].text, "bravo");
            session.redo();
            assert_eq!(session.blocks().len(), 1);
            assert_eq!(session.blocks()[0].text, "alvo");

            // The same range with an insertion: "al" + "Z" + "vo", still one
            // undo step and still one surviving block.
            session.undo();
            let (block, caret) = session
                .replace_document_range(first, 2, second, 3, "Z")
                .expect("range replacement with insert");
            assert_eq!(block, first);
            assert_eq!(caret, 3);
            assert_eq!(session.blocks().len(), 1);
            assert_eq!(session.blocks()[0].text, "alZvo");
            session.undo();
            assert_eq!(session.blocks().len(), 2);
            assert_eq!(session.blocks()[0].text, "alpha");
            session.redo();
            assert_eq!(session.blocks().len(), 1);
            assert_eq!(session.blocks()[0].text, "alZvo");
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.blocks().len(), 1);
        assert_eq!(reopened.blocks()[0].text, "alZvo");
        Ok(())
    }

    #[test]
    fn database_block_and_rows_use_core_history_and_reopen_from_sqlite() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-database-table");
        let path = scratch.path().join("test.db");
        {
            let mut session = Session::open(&path)?;
            let block = session.blocks()[0].id;
            let db = session
                .make_database(block, "项目库".into())
                .expect("database created");
            assert_eq!(session.databases.database(db).unwrap().name, "项目库");
            let title = session.databases.title_property(db).unwrap().id;
            assert!(
                session
                    .databases
                    .properties_of(db)
                    .any(|property| property.id == title)
            );
            assert_eq!(session.databases.views_of(db).count(), 1);
            let status_property = session
                .add_database_property(
                    block,
                    "状态".into(),
                    quire_core::core::database::PropertyKind::Text,
                )
                .expect("property created");
            assert!(session.rename_database_property(block, status_property, "进度")?);
            assert_eq!(
                session
                    .databases
                    .properties
                    .iter()
                    .find(|property| property.id == status_property)
                    .unwrap()
                    .name,
                "进度"
            );
            session.undo();
            assert_eq!(
                session
                    .databases
                    .properties
                    .iter()
                    .find(|property| property.id == status_property)
                    .unwrap()
                    .name,
                "状态"
            );
            session.redo();
            let done_property = session
                .add_database_property(
                    block,
                    "完成".into(),
                    quire_core::core::database::PropertyKind::Checkbox,
                )
                .expect("checkbox property created");
            let formula_property = session
                .add_database_property(
                    block,
                    "计算".into(),
                    quire_core::core::database::PropertyKind::Text,
                )
                .expect("formula property created");
            assert!(session.set_database_property_kind(
                block,
                formula_property,
                quire_core::core::database::PropertyKind::Formula,
            )?);
            assert!(
                session
                    .set_database_formula(block, formula_property, "1 +")
                    .is_err()
            );
            assert!(
                session
                    .set_database_formula(block, formula_property, "[计算]")
                    .is_err()
            );
            assert!(session.set_database_formula(block, formula_property, "1 + 2")?);
            session.undo();
            assert!(
                quire_core::core::database_formula::config_formula(
                    &session
                        .databases
                        .properties
                        .iter()
                        .find(|property| property.id == formula_property)
                        .unwrap()
                        .config
                )
                .is_none()
            );
            session.redo();
            let view_id = session.add_database_view(block).expect("view created");
            assert_eq!(session.databases.views_of(db).count(), 2);
            session.undo();
            assert_eq!(session.databases.views_of(db).count(), 1);
            session.redo();
            assert_eq!(session.databases.views_of(db).count(), 2);
            assert!(session.rename_database_view(block, view_id, "任务清单")?);
            assert_eq!(
                session
                    .databases
                    .views
                    .iter()
                    .find(|view| view.id == view_id)
                    .unwrap()
                    .name,
                "任务清单"
            );
            session.undo();
            assert_eq!(
                session
                    .databases
                    .views
                    .iter()
                    .find(|view| view.id == view_id)
                    .unwrap()
                    .name,
                "表格 2"
            );
            session.redo();
            let mut definition = quire_core::core::database_view::ViewDefinition::new();
            definition.set_sorts(&[quire_core::core::database::SortSpec::of(
                session.databases.title_property(db).unwrap(),
                false,
            )
            .unwrap()]);
            let sorted_definition = definition.to_text();
            assert!(session.set_database_view_definition(
                block,
                view_id,
                sorted_definition.clone()
            )?);
            session.set_setting(
                format!("gpui.database-view.{}", db.0),
                view_id.0.to_string(),
            );
            session.undo();
            assert!(
                session
                    .databases
                    .views
                    .iter()
                    .find(|view| view.id == view_id)
                    .unwrap()
                    .definition
                    .is_empty()
            );
            session.redo();
            assert_eq!(
                session
                    .databases
                    .views
                    .iter()
                    .find(|view| view.id == view_id)
                    .unwrap()
                    .definition,
                sorted_definition
            );
            let all_column_ids =
                quire_core::core::database_view::all_columns(&session.databases, db);
            let mut definition =
                quire_core::core::database_view::ViewDefinition::parse(&sorted_definition);
            definition.hide(done_property, &all_column_ids);
            let hidden_done_definition = definition.to_text();
            assert!(session.set_database_view_definition(
                block,
                view_id,
                hidden_done_definition.clone()
            )?);
            session.undo();
            assert!(
                quire_core::core::database_view::view_columns(
                    &session.databases,
                    db,
                    session
                        .databases
                        .views
                        .iter()
                        .find(|view| view.id == view_id)
                        .unwrap()
                )
                .iter()
                .any(|column| column.id == done_property)
            );
            session.redo();
            assert_eq!(
                session
                    .databases
                    .views
                    .iter()
                    .find(|view| view.id == view_id)
                    .unwrap()
                    .definition,
                hidden_done_definition
            );
            let record = session.add_database_record(block).expect("record created");
            assert!(session.set_database_cell(block, record, title, "进行中")?);
            assert!(session.set_database_cell(block, record, status_property, "12")?);
            assert_eq!(
                session.repo.cell(record, status_property)?,
                CellValue::Text("12".into())
            );
            assert!(session.set_database_property_kind(
                block,
                status_property,
                quire_core::core::database::PropertyKind::Number,
            )?);
            assert_eq!(
                session.repo.cell(record, status_property)?,
                CellValue::Empty,
                "text is not presented as a number until the user re-enters it"
            );
            session.undo();
            assert_eq!(
                session
                    .databases
                    .properties
                    .iter()
                    .find(|property| property.id == status_property)
                    .unwrap()
                    .kind,
                quire_core::core::database::PropertyKind::Text
            );
            assert_eq!(
                session.repo.cell(record, status_property)?,
                CellValue::Text("12".into()),
                "undo must reveal the untouched value"
            );
            session.redo();
            assert!(session.set_database_cell(block, record, done_property, "true")?);
            assert_eq!(
                session.repo.cell(record, title)?,
                CellValue::Text("进行中".into())
            );
            assert_eq!(
                session.repo.cell(record, status_property)?,
                CellValue::Empty
            );
            assert_eq!(
                session.repo.cell(record, done_property)?,
                CellValue::Flag(true)
            );
            session.undo();
            assert_eq!(session.repo.cell(record, done_property)?, CellValue::Empty);
            session.redo();
            let second_record = session
                .add_database_record(block)
                .expect("second record created");
            assert!(session.set_database_cell(block, second_record, title, "Alpha")?);
            session.persistence.force_flush()?;
            assert_eq!(session.repo.record_count(db)?, 2);
            assert_eq!(session.repo.record(record)?.unwrap().db, db);
            let active_view = session
                .databases
                .views
                .iter()
                .find(|view| view.id == view_id)
                .unwrap();
            let columns =
                quire_core::core::database_view::view_columns(&session.databases, db, active_view)
                    .into_iter()
                    .filter(|property| !property.kind.is_title())
                    .collect::<Vec<_>>();
            let rules =
                quire_core::core::database_view::ViewDefinition::parse(&active_view.definition)
                    .rules(db, &session.databases);
            let rows = session.repo.window_rows(
                &quire_core::core::database::RowRequest {
                    db,
                    title,
                    columns: &columns,
                    sorts: &rules.sorts,
                    filter: rules.filter.as_ref(),
                    search: None,
                },
                quire_core::core::database::RowWindow { start: 0, end: 20 },
            )?;
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].cells.len(), 2);
            assert_eq!(rows[0].title, "Alpha");
            assert_eq!(rows[1].title, "进行中");
            assert_eq!(rows[1].cells[0], "");
            assert_eq!(rows[0].cells[1], "");
            assert_eq!(rows[1].cells[1], "");
            assert!(!columns.iter().any(|column| column.id == done_property));
            assert_eq!(
                session
                    .repo
                    .filtered_count(&quire_core::core::database::RowRequest {
                        db,
                        title,
                        columns: &columns,
                        sorts: &rules.sorts,
                        filter: rules.filter.as_ref(),
                        search: Some("Alpha"),
                    })?,
                1
            );
            assert!(session.delete_database_record(block, second_record)?);
            assert_eq!(session.repo.record_count(db)?, 1);
            session.undo();
            assert_eq!(session.repo.record_count(db)?, 2);
            session.redo();
            assert_eq!(session.repo.record_count(db)?, 1);
            session.undo();
            session.persistence.force_flush()?;
            assert_eq!(session.repo.record_count(db)?, 2);
        }
        let mut reopened = Session::open(&path)?;
        let block = reopened
            .blocks()
            .iter()
            .find(|block| block.kind == BlockKind::Database)
            .unwrap();
        let db = block.db_ref.unwrap();
        assert_eq!(reopened.databases.database(db).unwrap().name, "项目库");
        assert_eq!(
            reopened.setting(&format!("gpui.database-view.{}", db.0)),
            Some("2")
        );
        assert!(
            reopened
                .databases
                .properties_of(db)
                .any(|property| property.name == "进度")
        );
        assert_eq!(
            reopened
                .databases
                .properties_of(db)
                .find(|property| property.name == "进度")
                .unwrap()
                .kind,
            quire_core::core::database::PropertyKind::Number
        );
        assert_eq!(reopened.databases.views_of(db).count(), 2);
        assert!(
            reopened
                .databases
                .views_of(db)
                .any(|view| view.name == "任务清单")
        );
        assert_eq!(reopened.repo.record_count(db)?, 2);
        assert!(
            reopened
                .databases
                .views_of(db)
                .any(|view| view.definition.contains("sorts"))
        );
        let active_view = reopened
            .databases
            .views_of(db)
            .find(|view| view.definition.contains("sorts"))
            .unwrap();
        assert!(
            !quire_core::core::database_view::view_columns(&reopened.databases, db, active_view)
                .iter()
                .any(|column| column.name == "完成")
        );
        let record = reopened.repo.records_of(db)?[0].id;
        let title = reopened.databases.title_property(db).unwrap().id;
        let status = reopened
            .databases
            .properties_of(db)
            .find(|property| property.name == "进度")
            .unwrap()
            .id;
        let done = reopened
            .databases
            .properties_of(db)
            .find(|property| property.name == "完成")
            .unwrap()
            .id;
        assert_eq!(
            reopened.repo.cell(record, title)?,
            CellValue::Text("进行中".into())
        );
        assert_eq!(reopened.repo.cell(record, status)?, CellValue::Empty);
        assert!(reopened.set_database_property_kind(
            block.id,
            status,
            quire_core::core::database::PropertyKind::Text,
        )?);
        assert_eq!(
            reopened.repo.cell(record, status)?,
            CellValue::Text("12".into()),
            "restoring the prior type after reopening must reveal the stored value"
        );
        assert_eq!(reopened.repo.cell(record, done)?, CellValue::Flag(true));
        Ok(())
    }

    #[test]
    fn opening_database_record_lazily_creates_and_reuses_its_child_page() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-database-record-page");
        let path = scratch.path().join("test.db");
        let (page_id, record_id, parent_id, page_count) = {
            let mut session = Session::open(&path)?;
            let block = session.blocks()[0].id;
            let parent = session.page.id;
            let database = session
                .make_database(block, "工作项目".into())
                .expect("database created");
            let title = session.databases.title_property(database).unwrap().id;
            let record = session
                .add_database_record(block)
                .expect("bare record created");
            session.set_database_cell(block, record, title, "规划复核")?;

            let page = session
                .open_database_record(block, record)?
                .expect("record page created");
            assert_eq!(
                session.page.id, parent,
                "opening the row prepares its page without navigating"
            );
            assert_eq!(
                session
                    .pages
                    .iter()
                    .find(|candidate| candidate.id == page)
                    .unwrap()
                    .title,
                "规划复核"
            );
            assert_eq!(
                session
                    .pages
                    .iter()
                    .find(|candidate| candidate.id == page)
                    .unwrap()
                    .parent,
                Some(parent)
            );
            assert_eq!(session.repo.record(record)?.unwrap().page, Some(page));
            assert_eq!(session.document.page_blocks(page).len(), 1);

            let count = session.pages.len();
            assert_eq!(session.open_database_record(block, record)?, Some(page));
            assert_eq!(
                session.pages.len(),
                count,
                "reopening must not mint a duplicate page"
            );
            session.persistence.force_flush()?;
            (page, record, parent, count)
        };

        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.repo.record(record_id)?.unwrap().page,
            Some(page_id)
        );
        assert_eq!(
            reopened
                .pages
                .iter()
                .find(|page| page.id == page_id)
                .unwrap()
                .parent,
            Some(parent_id)
        );
        assert_eq!(reopened.pages.len(), page_count);
        assert_eq!(reopened.document.page_blocks(page_id).len(), 1);
        Ok(())
    }

    #[test]
    fn linked_database_block_shares_the_entity_and_undoes_atomically() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-linked-database");
        let path = scratch.path().join("test.db");
        let (database, linked);
        {
            let mut session = Session::open(&path)?;
            let source = session.blocks()[0].id;
            database = session
                .make_database(source, "原始数据库".into())
                .expect("create source database");
            session.execute(Command::AppendBlock {
                kind: BlockKind::Paragraph,
                text: String::new(),
            });
            linked = session.blocks().last().unwrap().id;
            session.replace(linked, "/链接视图".into(), true);

            assert!(session.link_database(linked, database));
            let block = session.document.block(linked).unwrap();
            assert_eq!(block.kind, BlockKind::Database);
            assert_eq!(block.db_ref, Some(database));
            assert!(block.text.is_empty());
            assert_eq!(
                session
                    .blocks()
                    .iter()
                    .filter(|block| block.db_ref == Some(database))
                    .count(),
                2
            );

            session.undo();
            let restored = session.document.block(linked).unwrap();
            assert_eq!(restored.kind, BlockKind::Paragraph);
            assert_eq!(restored.db_ref, None);
            assert_eq!(restored.text, "/链接视图");
            session.redo();
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.document.block(linked).unwrap().db_ref,
            Some(database)
        );
        assert_eq!(
            reopened
                .blocks()
                .iter()
                .filter(|block| block.db_ref == Some(database))
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn folding_a_toggle_block_is_undoable_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-toggle-fold-history");
        let path = scratch.path().join("test.db");
        let id;
        {
            let mut session = Session::open(&path)?;
            id = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id,
                kind: BlockKind::Toggle,
            });
            session.set_block_folded(id, true);
            assert!(session.document.block(id).unwrap().folded);

            session.undo();
            assert!(!session.document.block(id).unwrap().folded);
            session.redo();
            assert!(session.document.block(id).unwrap().folded);
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert!(reopened.document.block(id).unwrap().folded);
        Ok(())
    }

    #[test]
    fn saving_a_database_record_as_template_prefills_future_records() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-database-record-template");
        let path = scratch.path().join("test.db");
        let (database, title, completed) = {
            let mut session = Session::open(&path)?;
            let block = session.blocks()[0].id;
            let database = session
                .make_database(block, "事项".into())
                .expect("database created");
            let title = session.databases.title_property(database).unwrap().id;
            let completed = session
                .add_database_property(
                    block,
                    "完成".into(),
                    quire_core::core::database::PropertyKind::Checkbox,
                )
                .expect("checkbox property created");
            let source = session
                .add_database_record(block)
                .expect("source record created");
            session.set_database_cell(block, source, title, "每周规划")?;
            session.set_database_cell(block, source, completed, "true")?;

            assert!(session.save_database_record_as_template(block, source)?);
            assert!(!session.save_database_record_as_template(block, source)?);
            session.undo();
            assert!(
                quire_core::core::database_template::cells_of(
                    &session.databases.database(database).unwrap().template
                )
                .is_empty()
            );
            session.redo();
            assert_eq!(
                quire_core::core::database_template::cells_of(
                    &session.databases.database(database).unwrap().template
                ),
                vec![
                    (
                        title,
                        quire_core::core::database::CellValue::Text("每周规划".into())
                    ),
                    (completed, quire_core::core::database::CellValue::Flag(true)),
                ]
            );

            let created = session
                .submit_database_form(block, &[])
                .expect("empty form should create a record from saved defaults");
            session.persistence.force_flush()?;
            assert_eq!(
                session.repo.cell(created, title)?,
                quire_core::core::database::CellValue::Text("每周规划".into())
            );
            assert_eq!(
                session.repo.cell(created, completed)?,
                quire_core::core::database::CellValue::Flag(true)
            );
            session.persistence.force_flush()?;
            (database, title, completed)
        };

        let reopened = Session::open(&path)?;
        let template = &reopened.databases.database(database).unwrap().template;
        assert_eq!(
            quire_core::core::database_template::cells_of(template),
            vec![
                (
                    title,
                    quire_core::core::database::CellValue::Text("每周规划".into())
                ),
                (completed, quire_core::core::database::CellValue::Flag(true)),
            ]
        );
        Ok(())
    }

    #[test]
    fn database_form_validates_then_creates_all_fields_as_one_undoable_record() -> Result<()> {
        use quire_core::core::database::{CellValue, PropertyKind};

        let scratch = quire_core::testing::ScratchDir::new("gpui-database-form");
        let path = scratch.path().join("form.db");
        let (block, db, title, amount, status, record);
        {
            let mut session = Session::open(&path)?;
            block = session.blocks()[0].id;
            db = session
                .make_database(block, "表单项目".into())
                .expect("database created");
            title = session.databases.title_property(db).unwrap().id;
            amount = session
                .add_database_property(block, "工时".into(), PropertyKind::Number)
                .context("number property created")?;
            status = session
                .add_database_property(block, "状态".into(), PropertyKind::Select)
                .context("select property created")?;
            assert!(session.add_database_property_option(block, status, "进行中")?);

            let invalid = vec![(title, "无效表单不应创建".into()), (amount, "NaN".into())];
            assert!(session.submit_database_form(block, &invalid).is_err());
            assert_eq!(session.repo.records_of(db)?.len(), 0);

            let fields = vec![
                (title, "表单创建的记录".into()),
                (amount, "12.5".into()),
                (status, "进行中".into()),
            ];
            record = session.submit_database_form(block, &fields)?;
            session.persistence.force_flush()?;
            assert_eq!(session.repo.records_of(db)?.len(), 1);
            assert_eq!(
                session.repo.cell(record, title)?,
                CellValue::Text("表单创建的记录".into())
            );
            assert_eq!(session.repo.cell(record, amount)?, CellValue::Number(12.5));
            assert!(matches!(
                session.repo.cell(record, status)?,
                CellValue::Text(_)
            ));

            session.undo();
            session.persistence.force_flush()?;
            assert_eq!(
                session.repo.records_of(db)?.len(),
                0,
                "one undo removes the record and all its values"
            );
            session.redo();
            session.persistence.force_flush()?;
            assert_eq!(session.repo.records_of(db)?.len(), 1);
        }
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.repo.records_of(db)?.len(), 1);
        assert_eq!(
            reopened.repo.cell(record, title)?,
            CellValue::Text("表单创建的记录".into())
        );
        assert_eq!(reopened.repo.cell(record, amount)?, CellValue::Number(12.5));
        Ok(())
    }

    #[test]
    fn replacing_link_target_preserves_outer_ranges_and_undoes_as_one_entry() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-link-replace");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let id = session.blocks()[0].id;
        session.replace(id, "alpha beta gamma".into(), false);
        session.set_link(id, 0, 16, "https://old.example".into());

        session.set_link(id, 6, 10, "https://new.example".into());
        let links = session.document.block(id).unwrap().marks.clone();
        assert_eq!(links.len(), 3);
        assert_eq!((links[0].start, links[0].end), (0, 6));
        assert_eq!(links[0].url, "https://old.example");
        assert_eq!((links[1].start, links[1].end), (6, 10));
        assert_eq!(links[1].url, "https://new.example");
        assert_eq!((links[2].start, links[2].end), (10, 16));
        assert_eq!(links[2].url, "https://old.example");

        session.undo();
        let links = &session.document.block(id).unwrap().marks;
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].start, links[0].end), (0, 16));
        assert_eq!(links[0].url, "https://old.example");
        session.redo();
        let links = &session.document.block(id).unwrap().marks;
        assert_eq!(links.len(), 3);
        assert_eq!(links[1].url, "https://new.example");
        Ok(())
    }

    #[test]
    fn markdown_import_creates_a_new_persisted_page() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-markdown-import");
        let path = scratch.path().join("test.db");
        let imported_page;
        {
            let mut session = Session::open(&path)?;
            let original_page = session.page.id;
            imported_page = session.import_markdown(
                "Imported notes".into(),
                "# Heading\n\n- first item\n- second item\n\n[site](https://example.com)\n",
            );
            assert_ne!(original_page, imported_page);
            assert_eq!(session.page.id, imported_page);
            assert_eq!(session.page.title, "Imported notes");
            let blocks = session.blocks();
            assert_eq!(blocks.len(), 4);
            assert_eq!(blocks[0].kind, BlockKind::Heading1);
            assert_eq!(blocks[1].kind, BlockKind::Bullet);
            assert_eq!(blocks[2].kind, BlockKind::Bullet);
            assert_eq!(blocks[3].marks[0].url, "https://example.com");
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert!(
            reopened
                .pages
                .iter()
                .any(|page| { page.id == imported_page && page.title == "Imported notes" })
        );
        let imported = reopened.document.page_blocks(imported_page);
        assert_eq!(imported.len(), 4);
        assert_eq!(imported[0].text, "Heading");
        assert_eq!(imported[3].marks[0].url, "https://example.com");
        Ok(())
    }

    #[test]
    fn backlink_projection_finds_page_blocks_after_flush_and_reopen() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-backlinks");
        let path = scratch.path().join("test.db");
        let (target_page, source_page, source_block);
        {
            let mut session = Session::open(&path)?;
            target_page = session.page.id;
            source_page = session.create_page(None);
            source_block = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id: source_block,
                kind: BlockKind::Page,
            });
            session.document.apply(&[Change::BlockRefSet {
                id: source_block,
                page: Some(target_page),
            }]);
            session.persistence.record(vec![Change::BlockRefSet {
                id: source_block,
                page: Some(target_page),
            }]);
            session.persistence.force_flush()?;
            let refs = session.repo.references(target_page, 20)?;
            assert_eq!(refs.len(), 1);
            assert_eq!(refs[0].page, source_page);
            assert_eq!(refs[0].block, source_block);
            assert!(refs[0].block_level);
            assert_eq!(session.repo.reference_count(target_page)?, 1);
        }
        let reopened = Session::open(&path)?;
        let refs = reopened.repo.references(target_page, 20)?;
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].page, source_page);
        assert_eq!(refs[0].block, source_block);
        Ok(())
    }

    #[test]
    fn synced_block_follows_source_and_undoes_its_reference() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-synced-block");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let source = session.blocks()[0].id;
        session.execute(Command::ReplaceText {
            id: source,
            text: "live source".into(),
        });
        session.create_page(None);
        let synced = session.blocks()[0].id;
        session.execute(Command::SetBlockType {
            id: synced,
            kind: BlockKind::Synced,
        });
        assert!(session.set_sync_source(synced, Some(source)));
        assert_eq!(
            session.document.block(synced).unwrap().sync_ref,
            Some(source)
        );
        assert!(session.document.block(synced).unwrap().text.is_empty());
        session.undo();
        assert_eq!(session.document.block(synced).unwrap().sync_ref, None);
        session.redo();
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.document.block(synced).unwrap().sync_ref,
            Some(source)
        );
        assert_eq!(reopened.document.block(source).unwrap().text, "live source");
        Ok(())
    }

    #[test]
    fn page_reference_clears_old_text_and_undoes_target_change() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-reference");
        let path = scratch.path().join("test.db");
        let (source_page, target_page, block_id);
        {
            let mut session = Session::open(&path)?;
            source_page = session.page.id;
            target_page = session.create_page(None);
            block_id = session.blocks()[0].id;
            session.replace(block_id, "old block label".into(), true);
            session.execute(Command::SetBlockType {
                id: block_id,
                kind: BlockKind::Link,
            });
            assert!(session.set_page_reference(block_id, Some(source_page)));
            assert_eq!(
                session.document.block(block_id).unwrap().page_ref,
                Some(source_page)
            );
            assert!(session.document.block(block_id).unwrap().text.is_empty());
            session.undo();
            assert_eq!(session.document.block(block_id).unwrap().page_ref, None);
            assert_eq!(
                session.document.block(block_id).unwrap().text,
                "old block label"
            );
            session.redo();
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened.document.block(block_id).unwrap().page_ref,
            Some(source_page)
        );
        assert!(reopened.pages.iter().any(|page| page.id == target_page));
        Ok(())
    }

    #[test]
    fn page_mention_is_an_atomic_undoable_reference() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-mention");
        let path = scratch.path().join("test.db");
        let (target_page, source_page, block_id);
        {
            let mut session = Session::open(&path)?;
            target_page = session.page.id;
            session.create_page(None);
            source_page = session.page.id;
            block_id = session.blocks()[0].id;
            session.execute(Command::ReplaceText {
                id: block_id,
                text: "see @未".into(),
            });
            session.execute(Command::InsertReference {
                id: block_id,
                at: 4,
                label: "未命名".into(),
                kind: quire_core::core::types::MarkKind::Mention,
                url: quire_core::core::page_uri(target_page),
                date: None,
            });
            let block = session.document.block(block_id).unwrap();
            assert_eq!(block.page, source_page);
            assert_eq!(block.text, "see 未命名");
            assert_eq!(block.marks.len(), 1);
            assert_eq!(
                block.marks[0].kind,
                quire_core::core::types::MarkKind::Mention
            );
            assert_eq!(block.marks[0].url, quire_core::core::page_uri(target_page));
            session.undo();
            assert_eq!(session.document.block(block_id).unwrap().text, "see @未");
            assert!(session.document.block(block_id).unwrap().marks.is_empty());
            session.redo();
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let mention = &reopened.document.block(block_id).unwrap().marks[0];
        assert_eq!(mention.kind, quire_core::core::types::MarkKind::Mention);
        assert_eq!(mention.url, quire_core::core::page_uri(target_page));
        Ok(())
    }

    #[test]
    fn date_mention_is_atomic_and_survives_reopen() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-date-mention");
        let path = scratch.path().join("test.db");
        let block_id;
        let today = quire_core::core::today_iso();
        {
            let mut session = Session::open(&path)?;
            block_id = session.blocks()[0].id;
            session.execute(Command::ReplaceText {
                id: block_id,
                text: "@today".into(),
            });
            session.execute(Command::InsertReference {
                id: block_id,
                at: 0,
                label: today.clone(),
                kind: quire_core::core::types::MarkKind::Date,
                url: String::new(),
                date: Some(today.clone()),
            });
            let block = session.document.block(block_id).unwrap();
            assert_eq!(block.text, today);
            assert_eq!(block.marks.len(), 1);
            assert_eq!(block.marks[0].kind, quire_core::core::types::MarkKind::Date);
            assert_eq!(block.marks[0].date.as_deref(), Some(today.as_str()));
            session.undo();
            assert_eq!(session.document.block(block_id).unwrap().text, "@today");
            assert!(session.document.block(block_id).unwrap().marks.is_empty());
            session.redo();
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let block = reopened.document.block(block_id).unwrap();
        assert_eq!(block.text, today);
        assert_eq!(block.marks.len(), 1);
        assert_eq!(block.marks[0].kind, quire_core::core::types::MarkKind::Date);
        assert_eq!(block.marks[0].date.as_deref(), Some(today.as_str()));
        Ok(())
    }

    #[test]
    fn organizer_capture_suggestions_match_full_or_leaf_tags_and_cap_results() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-capture-tags");
        let mut session = Session::open(&scratch.path().join("capture.db"))?;
        let note = session.create_note();
        session.update_note_editor(
            note,
            "tag source".into(),
            String::new(),
            vec![
                "设计/复刻".into(),
                "工程/复刻".into(),
                "复刻".into(),
                "项目".into(),
                "计划".into(),
                "窗口".into(),
                "主题".into(),
            ],
        );
        let task = session.create_task("task source".into());
        session.set_task_tags(task, vec!["设计".into()]);

        assert_eq!(
            session.organizer_tag_suggestions("记录 #复"),
            ["复刻", "工程/复刻", "设计/复刻"]
        );
        assert_eq!(
            session.organizer_tag_suggestions("记录 #设计"),
            ["设计", "设计/复刻"]
        );
        assert_eq!(session.organizer_tag_suggestions("记录 #").len(), 5);
        assert!(
            session
                .organizer_tag_suggestions("记录 #复 别的")
                .is_empty()
        );
        assert!(session.organizer_tag_suggestions("没有标签").is_empty());
        Ok(())
    }

    #[test]
    fn organizer_delete_waits_for_undo_window_and_superseding_delete_commits_previous() -> Result<()>
    {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-deferred-delete");
        let mut session = Session::open(&scratch.path().join("test.db"))?;
        let first = session.create_note();
        let second = session.create_note();
        let (first_token, committed) = session.defer_trash_notes(&[first], "delete first".into());
        assert!(!committed);
        assert!(session.note_delete_is_pending(first));
        assert!(!session.organizer.note(first).unwrap().is_trashed());

        let (second_token, committed) =
            session.defer_trash_notes(&[second], "delete second".into());
        assert!(committed);
        assert!(session.organizer.note(first).unwrap().is_trashed());
        assert!(session.note_delete_is_pending(second));
        assert!(!session.commit_pending_organizer_delete(first_token));
        assert!(session.undo_pending_organizer_delete());
        assert!(!session.organizer.note(second).unwrap().is_trashed());

        let (final_token, committed) = session.defer_trash_notes(&[second], "delete second".into());
        assert!(!committed);
        assert!(session.commit_pending_organizer_delete(final_token));
        assert!(!session.commit_pending_organizer_delete(second_token));
        assert!(session.organizer.note(second).unwrap().is_trashed());
        assert!(session.undo_organizer());
        assert!(!session.organizer.note(second).unwrap().is_trashed());

        let task = session.create_task("临时任务".into());
        let (task_token, committed) = session.defer_trash_tasks(&[task], "delete task".into());
        assert!(!committed);
        assert!(session.task_delete_is_pending(task));
        assert!(!session.organizer.task(task).unwrap().is_trashed());
        assert!(session.commit_pending_organizer_delete(task_token));
        assert!(session.organizer.task(task).unwrap().is_trashed());
        assert!(session.undo_organizer());
        assert!(!session.organizer.task(task).unwrap().is_trashed());
        Ok(())
    }

    #[test]
    fn organizer_note_crud_undo_and_reopen_use_core_changes() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-note");
        let path = scratch.path().join("test.db");
        let note_id;
        {
            let mut session = Session::open(&path)?;
            note_id = session.create_note();
            assert_eq!(session.organizer.note(note_id).unwrap().title, "新建笔记");
            assert!(session.update_note_content(
                note_id,
                "项目记录".into(),
                "第一行\n第二行".into(),
            ));
            let note = session.organizer.note(note_id).unwrap();
            assert_eq!(note.title, "项目记录");
            assert_eq!(note.body, "第一行\n第二行");
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.note(note_id).unwrap().title, "新建笔记");
            assert!(session.redo_organizer());
            assert!(session.update_note_editor(
                note_id,
                "项目记录".into(),
                "第一行\n第二行".into(),
                vec!["设计".into(), "复刻".into()],
            ));
            assert_eq!(
                session.organizer.note(note_id).unwrap().tags,
                ["设计", "复刻"]
            );
            assert!(session.undo_organizer());
            assert!(session.organizer.note(note_id).unwrap().tags.is_empty());
            assert!(session.redo_organizer());
            assert!(session.set_note_pinned(note_id, true));
            assert!(session.organizer.note(note_id).unwrap().pinned);
            assert!(session.set_note_trashed(note_id, true));
            assert!(session.organizer.note(note_id).unwrap().is_trashed());
            assert!(session.undo_organizer());
            assert!(!session.organizer.note(note_id).unwrap().is_trashed());
            assert!(session.redo_organizer());
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let note = reopened.organizer.note(note_id).unwrap();
        assert_eq!(note.title, "项目记录");
        assert_eq!(note.body, "第一行\n第二行");
        assert_eq!(note.tags, ["设计", "复刻"]);
        assert!(!note.uuid.is_empty());
        assert!(note.pinned);
        assert!(note.is_trashed());
        Ok(())
    }

    #[test]
    fn organizer_json_commands_apply_and_report_per_operation() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-json-commands");
        let path = scratch.path().join("test.db");
        let note_id;
        {
            let mut session = Session::open(&path)?;
            let report = session.apply_organizer_commands(
                false,
                r#"{"operations":[
                {"action":"create","title":"Inbox note","content":"first","tags":["work"]}
            ]}"#,
            )?;
            assert!(report.contains("成功 1 / 失败 0"), "{report}");
            note_id = session.organizer.live_notes().next().unwrap().id;
            let uuid = session.organizer.note(note_id).unwrap().uuid.clone();
            let report = session.apply_organizer_commands(
                false,
                &format!(
                    r#"{{"operations":[
                {{"action":"update","uuid":"{uuid}","title":"Updated","content":"body"}},
                {{"action":"add_tags","uuid":"{uuid}","tags":["important"]}},
                {{"action":"comment","uuid":"{uuid}","content":"reviewed"}},
                {{"action":"unsupported","uuid":"{uuid}"}}
            ]}}"#
                ),
            )?;
            assert!(report.contains("成功 3 / 失败 1"), "{report}");
            assert!(report.contains("笔记不支持动作 unsupported"), "{report}");
            let note = session.organizer.note(note_id).unwrap();
            assert_eq!(note.title, "Updated");
            assert_eq!(note.body, "body");
            assert_eq!(note.tags, ["work", "important"]);
            assert!(session.undo_organizer());
            let note = session.organizer.note(note_id).unwrap();
            assert_eq!(note.title, "Inbox note");
            assert_eq!(note.body, "first");
            assert_eq!(note.tags, ["work"]);
            assert!(session.redo_organizer());
            let note = session.organizer.note(note_id).unwrap();
            assert_eq!(note.title, "Updated");
            assert_eq!(note.body, "body");
            assert_eq!(note.tags, ["work", "important"]);
            assert!(session.set_note_trashed(note_id, true));
            let report = session.apply_organizer_commands(
                false,
                &format!(
                    r#"{{"operations":[
                {{"action":"restore","uuid":"{uuid}"}}
            ]}}"#
                ),
            )?;
            assert!(report.contains("成功 1 / 失败 0"), "{report}");
            assert!(!session.organizer.note(note_id).unwrap().is_trashed());
            let report = session.apply_organizer_commands(true, r#"{"operations":[
                {"action":"create","title":"Task from JSON","content":"notes","tags":["triage"],"priority":2},
                {"action":"add_subtask","id":1,"title":"Check"},
                {"action":"set_subtask","id":1,"subtask_id":1,"completed":true},
                {"action":"set_completed","id":1,"completed":true}
            ]}"#)?;
            assert!(report.contains("成功 4 / 失败 0"), "{report}");
            let task = session
                .organizer
                .live_tasks()
                .find(|task| task.title == "Task from JSON")
                .unwrap();
            assert_eq!(task.priority, Priority::Medium);
            assert!(task.done);
            assert_eq!(task.subtasks.len(), 1);
            assert!(task.subtasks[0].done);
            let task_id = task.id;
            assert!(session.undo_organizer());
            assert!(session.organizer.task(task_id).is_none());
            assert!(session.redo_organizer());
            assert!(session.organizer.task(task_id).is_some());
            let invalid_report = session.apply_organizer_commands(
                true,
                r#"{"operations":[
                {"action":"create","title":"Must not be created","due_date":"not-a-date"}
            ]}"#,
            )?;
            assert!(
                invalid_report.contains("成功 0 / 失败 1"),
                "{invalid_report}"
            );
            assert!(
                !session
                    .organizer
                    .live_tasks()
                    .any(|task| task.title == "Must not be created")
            );
            session.persistence.force_flush()?;
        }
        let mut reopened = Session::open(&path)?;
        assert_eq!(reopened.organizer.note(note_id).unwrap().title, "Updated");
        assert!(reopened.apply_organizer_commands(false, "{").is_err());
        Ok(())
    }

    #[test]
    fn organizer_capture_creates_one_atomic_note_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-capture");
        let db = scratch.path().join("capture.db");
        let id;
        {
            let mut session = Session::open(&db)?;
            id = session.create_note_with_content(
                String::new(),
                "记录一件事 #工作/项目".into(),
                vec!["工作/项目".into()],
            );
            let note = session.organizer.note(id).unwrap();
            assert_eq!(note.title, "");
            assert_eq!(note.body, "记录一件事 #工作/项目");
            assert_eq!(note.tags, ["工作/项目"]);
            assert!(session.undo_organizer());
            assert!(session.organizer.note(id).is_none());
            assert!(session.redo_organizer());
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&db)?;
        let note = reopened.organizer.note(id).unwrap();
        assert_eq!(note.body, "记录一件事 #工作/项目");
        assert_eq!(note.tags, ["工作/项目"]);
        Ok(())
    }

    #[test]
    fn organizer_note_reply_is_threaded_undoable_and_persistent() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-note-reply");
        let path = scratch.path().join("test.db");
        let parent = {
            let mut session = Session::open(&path)?;
            let parent = session.create_note();
            assert_eq!(
                session.create_note_reply(NoteId(9999), "orphan".into()),
                None
            );
            let reply = session
                .create_note_reply(parent, "第一条评论".into())
                .expect("existing parent accepts a reply");
            let note = session.organizer.note(reply).unwrap();
            assert_eq!(note.body, "第一条评论");
            assert_eq!(note.ref_note, Some(parent));
            assert!(session.undo_organizer());
            assert!(session.organizer.note(reply).is_none());
            assert!(session.redo_organizer());
            session.persistence.force_flush()?;
            parent
        };
        let reopened = Session::open(&path)?;
        let replies = reopened
            .organizer
            .live_notes()
            .filter(|note| note.ref_note == Some(parent))
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].body, "第一条评论");
        Ok(())
    }

    #[test]
    fn organizer_task_crud_completion_and_trash_use_core_history() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-task");
        let path = scratch.path().join("test.db");
        let task_id;
        let bulk_task_id;
        let list_id;
        {
            let mut session = Session::open(&path)?;
            task_id = session.create_task("发布 GPUI 版".into());
            bulk_task_id = session.create_task("检查安装包".into());
            assert!(session.set_tasks_done(&[task_id, bulk_task_id], true));
            assert!(session.organizer.task(task_id).unwrap().done);
            assert!(session.organizer.task(bulk_task_id).unwrap().done);
            assert!(session.undo_organizer());
            assert!(!session.organizer.task(task_id).unwrap().done);
            assert!(!session.organizer.task(bulk_task_id).unwrap().done);
            assert!(session.set_tasks_trashed(&[task_id, bulk_task_id], true));
            assert!(session.organizer.task(task_id).unwrap().is_trashed());
            assert!(session.organizer.task(bulk_task_id).unwrap().is_trashed());
            assert!(session.undo_organizer());
            assert!(!session.organizer.task(task_id).unwrap().is_trashed());
            assert!(!session.organizer.task(bulk_task_id).unwrap().is_trashed());
            assert_eq!(session.organizer.task(task_id).unwrap().list, ListId::INBOX);
            assert!(session.update_task_content(
                task_id,
                "发布候选版".into(),
                "检查安装包和回退说明".into(),
            ));
            assert!(session.set_task_priority(task_id, Priority::High));
            assert!(session.set_task_repeat(task_id, Repeat::Weekly));
            assert!(session.set_task_tags(task_id, vec!["发布".into(), "桌面端".into()]));
            assert!(session.undo_organizer());
            assert!(session.organizer.task(task_id).unwrap().tags.is_empty());
            assert!(session.redo_organizer());
            assert!(session.add_subtask(task_id, "核对安装包".into()));
            let subtask_id = session.organizer.task(task_id).unwrap().subtasks[0].id;
            assert!(session.set_subtask_done(task_id, subtask_id, true));
            assert!(session.undo_organizer());
            assert!(!session.organizer.task(task_id).unwrap().subtasks[0].done);
            assert!(session.redo_organizer());
            assert!(session.set_subtask_title(task_id, subtask_id, "核验发布包".into()));
            assert!(session.undo_organizer());
            assert_eq!(
                session.organizer.task(task_id).unwrap().subtasks[0].title,
                "核对安装包"
            );
            assert!(session.redo_organizer());
            assert!(session.set_task_due(task_id, Some("2026-11-02".into())));
            assert!(!session.set_task_due(task_id, Some("下周".into())));
            assert!(session.update_task_editor(
                task_id,
                "发布候选版".into(),
                "检查安装包和回退说明".into(),
                Some("2026-11-03".into()),
            ));
            assert!(session.set_task_done(task_id, true));
            assert!(
                session
                    .organizer
                    .task(task_id)
                    .unwrap()
                    .completed_at
                    .is_some()
            );
            assert!(session.undo_organizer());
            assert!(!session.organizer.task(task_id).unwrap().done);
            assert!(session.set_task_trashed(task_id, true));
            assert!(session.organizer.task(task_id).unwrap().is_trashed());
            assert!(session.undo_organizer());
            assert!(!session.organizer.task(task_id).unwrap().is_trashed());
            list_id = session.create_task_list("工作".into());
            let original_color = session.organizer.list(list_id).unwrap().color;
            assert!(session.update_task_list(list_id, "  项目发布  ".into(), ColorKind::Blue));
            assert_eq!(session.organizer.list(list_id).unwrap().name, "项目发布");
            assert_eq!(
                session.organizer.list(list_id).unwrap().color,
                ColorKind::Blue
            );
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.list(list_id).unwrap().name, "工作");
            assert_eq!(
                session.organizer.list(list_id).unwrap().color,
                original_color
            );
            assert!(session.redo_organizer());
            assert!(!session.update_task_list(list_id, "   ".into(), ColorKind::Red));
            assert!(session.set_task_list(task_id, list_id));
            assert_eq!(session.organizer.task(task_id).unwrap().list, list_id);
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.task(task_id).unwrap().list, ListId::INBOX);
            assert!(session.redo_organizer());
            assert_eq!(session.delete_task_list(list_id), Some(1));
            assert!(session.organizer.list(list_id).is_none());
            assert_eq!(session.organizer.task(task_id).unwrap().list, ListId::INBOX);
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.list(list_id).unwrap().name, "项目发布");
            assert_eq!(
                session.organizer.list(list_id).unwrap().color,
                ColorKind::Blue
            );
            assert_eq!(session.organizer.task(task_id).unwrap().list, list_id);
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let task = reopened.organizer.task(task_id).unwrap();
        assert_eq!(task.title, "发布候选版");
        assert_eq!(task.notes, "检查安装包和回退说明");
        assert_eq!(task.priority, Priority::High);
        assert_eq!(task.repeat, Repeat::Weekly);
        assert_eq!(task.tags, ["发布", "桌面端"]);
        assert_eq!(task.subtasks.len(), 1);
        assert!(task.subtasks[0].done);
        assert_eq!(task.subtasks[0].title, "核验发布包");
        assert_eq!(task.due.as_deref(), Some("2026-11-03"));
        assert!(!task.done);
        assert!(!task.is_trashed());
        assert_eq!(task.list, list_id);
        assert_eq!(reopened.organizer.list(list_id).unwrap().name, "项目发布");
        assert_eq!(
            reopened.organizer.list(list_id).unwrap().color,
            ColorKind::Blue
        );
        Ok(())
    }

    #[test]
    fn bulk_task_move_is_atomic_undoable_and_persistent() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-bulk-move");
        let path = scratch.path().join("test.db");
        let (first, second, destination);
        {
            let mut session = Session::open(&path)?;
            first = session.create_task("第一项".into());
            second = session.create_task("第二项".into());
            destination = session.create_task_list("工作".into());
            assert!(session.set_tasks_list(&[first, second, first], destination));
            assert_eq!(session.organizer.task(first).unwrap().list, destination);
            assert_eq!(session.organizer.task(second).unwrap().list, destination);
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.task(first).unwrap().list, ListId::INBOX);
            assert_eq!(session.organizer.task(second).unwrap().list, ListId::INBOX);
            assert!(session.redo_organizer());
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.organizer.task(first).unwrap().list, destination);
        assert_eq!(reopened.organizer.task(second).unwrap().list, destination);
        Ok(())
    }

    #[test]
    fn page_tree_drop_reparents_without_cycles_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-tree-drop");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let first = session.page.id;
        let second = session.create_page(None);

        assert!(session.can_move_page_under(second, Some(first)));
        assert!(session.move_page_under(second, Some(first)));
        assert_eq!(
            session
                .pages
                .iter()
                .find(|page| page.id == second)
                .unwrap()
                .parent,
            Some(first)
        );
        assert!(!session.can_move_page_under(first, Some(second)));
        assert!(!session.move_page_under(first, Some(second)));

        assert!(session.can_move_page_under(second, None));
        assert!(session.move_page_under(second, None));
        assert_eq!(
            session
                .pages
                .iter()
                .find(|page| page.id == second)
                .unwrap()
                .parent,
            None
        );
        session.persistence.force_flush()?;
        drop(session);

        let reopened = Session::open(&path)?;
        assert_eq!(
            reopened
                .pages
                .iter()
                .find(|page| page.id == second)
                .unwrap()
                .parent,
            None
        );
        Ok(())
    }

    #[test]
    fn page_tree_drop_puts_the_child_page_into_the_parent_body() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-tree-body-block");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let parent = session.page.id;
        let child = session.create_page(None);

        // The parent's body ends in a table (cells are child blocks). The card
        // must land after the whole grid, not between the table and its first
        // cell where the flat order would split the subtree.
        assert!(session.select_page(parent));
        let grid = session.blocks().last().unwrap().id;
        session.execute(Command::SetBlockType {
            id: grid,
            kind: BlockKind::Table,
        });

        assert!(session.move_page_under(child, Some(parent)));
        let blocks = session.document.page_blocks(parent);
        let card_index = blocks
            .iter()
            .position(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .expect("the dragged page appears in the body");
        let last_cell = blocks
            .iter()
            .rposition(|block| block.parent == Some(grid))
            .expect("the table has cells");
        assert!(
            card_index > last_cell,
            "the card appends after the grid's last cell"
        );
        let cards = blocks
            .iter()
            .filter(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), 1, "the dragged page appears once");
        let card = cards[0].id;

        // Moving the page to a different parent brings the one card along
        // instead of minting a second one: a page is never drawn twice and the
        // old body stops showing a page it no longer owns.
        let other = session.create_page(None);
        assert!(session.move_page_under(child, Some(other)));
        assert!(
            session
                .document
                .page_blocks(parent)
                .iter()
                .all(|block| block.page_ref != Some(child)),
            "the old parent's body loses the card"
        );
        let moved = session
            .document
            .page_blocks(other)
            .iter()
            .filter(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .collect::<Vec<_>>();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].id, card, "the same card moved, not a new one");

        session.persistence.force_flush()?;
        drop(session);

        let reopened = Session::open(&path)?;
        let persisted = reopened
            .document
            .page_blocks(other)
            .iter()
            .filter(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .collect::<Vec<_>>();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].id, card);
        Ok(())
    }

    #[test]
    fn page_block_insertion_creates_a_child_page_in_place() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-block-insert");
        let path = scratch.path().join("test.db");
        let (parent, block_id, child);
        {
            let mut session = Session::open(&path)?;
            parent = session.page.id;
            block_id = session.blocks()[0].id;
            session.replace(block_id, "新子页面".into(), true);
            child = session
                .create_page_block(block_id, "新子页面".into())
                .expect("a written line becomes a child page");
            let block = session.document.block(block_id).expect("the row survives");
            assert_eq!(block.kind, BlockKind::Page);
            assert_eq!(block.page_ref, Some(child));
            assert!(block.text.is_empty(), "the words became the page title");
            assert_eq!(
                session.document.page_blocks(parent).len(),
                1,
                "the row converted in place; it did not leave a second block"
            );
            let page = session
                .pages
                .iter()
                .find(|page| page.id == child)
                .expect("the child page exists");
            assert_eq!(page.parent, Some(parent));
            assert_eq!(page.title, "新子页面");

            // Undo restores the row but not the page: creating a page is not
            // an undoable block edit (the sidebar's new-page flow is the same).
            session.undo();
            let block = session.document.block(block_id).expect("the row survives");
            assert_eq!(block.kind, BlockKind::Paragraph);
            assert_eq!(block.page_ref, None);
            assert_eq!(block.text, "新子页面");
            assert!(session.pages.iter().any(|page| page.id == child));
            session.redo();
            assert_eq!(
                session.document.block(block_id).unwrap().page_ref,
                Some(child)
            );
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        let block = reopened.document.block(block_id).expect("the row persists");
        assert_eq!(block.kind, BlockKind::Page);
        assert_eq!(block.page_ref, Some(child));
        let page = reopened
            .pages
            .iter()
            .find(|page| page.id == child)
            .expect("the child page persists");
        assert_eq!(page.parent, Some(parent));
        assert_eq!(page.title, "新子页面");
        Ok(())
    }

    #[test]
    fn page_block_insertion_defaults_the_title_and_rejects_child_owners() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-block-defaults");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let block_id = session.blocks()[0].id;
        let child = session
            .create_page_block(block_id, String::new())
            .expect("an empty line makes an untitled page");
        assert_eq!(
            session
                .pages
                .iter()
                .find(|page| page.id == child)
                .unwrap()
                .title,
            "未命名"
        );

        // A list row's children are not the page's to keep: converting it
        // would hide them behind a card, so the request is refused instead.
        session.execute(Command::AppendBlock {
            kind: BlockKind::Bullet,
            text: "parent".into(),
        });
        let list_id = session
            .blocks()
            .iter()
            .find(|block| block.text == "parent")
            .map(|block| block.id)
            .unwrap();
        session.execute(Command::InsertBlockAfter {
            id: list_id,
            kind: BlockKind::Bullet,
            text: "child".into(),
        });
        let nested = session
            .blocks()
            .iter()
            .find(|block| block.text == "child")
            .map(|block| block.id)
            .unwrap();
        session.execute(Command::IndentList { id: nested });
        assert_eq!(
            session.document.block(nested).unwrap().parent,
            Some(list_id)
        );
        assert!(
            session.create_page_block(list_id, String::new()).is_none(),
            "a row with children cannot silently hide them behind a page card"
        );
        Ok(())
    }

    /// Pretend the file was written before the body-row repair existed.
    fn forget_page_body_backfill(session: &mut Session) {
        const KEY: &str = "gpui.page-body-blocks-v1";
        session.settings.remove(KEY);
        session
            .persistence
            .record(vec![Change::SettingDelete { key: KEY.into() }]);
    }

    #[test]
    fn opening_a_pre_fix_library_backfills_page_body_rows_once() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-body-backfill");
        let path = scratch.path().join("test.db");
        let (parent, child, record_page);
        {
            let mut session = Session::open(&path)?;
            parent = session.page.id;
            child = session.create_page(Some(parent));
            let card = session
                .document
                .page_blocks(parent)
                .iter()
                .find(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
                .map(|block| block.id)
                .expect("the new build draws the row");
            // A pre-fix library: the child is in the tree, the body has no row.
            assert!(session.select_page(parent));
            session.execute(Command::DeleteBlock { id: card });

            // A database record's page is a child in the tree but not a
            // subpage: its record row is its home, not the parent's body.
            let anchor = session.blocks().last().unwrap().id;
            session.make_database(anchor, "库".into());
            let record = session
                .add_database_record(anchor)
                .expect("a bare record is created");
            record_page = session
                .open_database_record(anchor, record)?
                .expect("opening the record makes its page");
            assert_eq!(
                session
                    .pages
                    .iter()
                    .find(|page| page.id == record_page)
                    .and_then(|page| page.parent),
                Some(parent)
            );

            forget_page_body_backfill(&mut session);
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        let cards = reopened
            .document
            .page_blocks(parent)
            .iter()
            .filter(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), 1, "the old child gets its body row");
        assert!(
            reopened
                .document
                .page_blocks(parent)
                .iter()
                .all(|block| block.page_ref != Some(record_page)),
            "a record face stays out of the body"
        );
        assert_eq!(
            reopened.setting("gpui.page-body-blocks-v1"),
            Some("true"),
            "the repair is marked done"
        );
        let card = cards[0].id;
        reopened.persistence.force_flush()?;
        drop(reopened);

        let again = Session::open(&path)?;
        let cards = again
            .document
            .page_blocks(parent)
            .iter()
            .filter(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), 1, "the second open adds nothing");
        assert_eq!(cards[0].id, card, "and keeps the row it made");
        Ok(())
    }

    #[test]
    fn page_body_repair_adopts_an_unresolved_row_instead_of_duplicating() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-body-adopt");
        let path = scratch.path().join("test.db");
        let (parent, child, placeholder);
        {
            let mut session = Session::open(&path)?;
            parent = session.page.id;
            child = session.create_page(Some(parent));
            let card = session
                .document
                .page_blocks(parent)
                .iter()
                .find(|block| block.kind == BlockKind::Page && block.page_ref == Some(child))
                .map(|block| block.id)
                .expect("the new build draws the row");
            assert!(session.select_page(parent));
            session.execute(Command::DeleteBlock { id: card });
            // The old "页面" conversion left a page row with no target; it is
            // exactly the slot the repair should fill.
            placeholder = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id: placeholder,
                kind: BlockKind::Page,
            });
            assert_eq!(session.document.block(placeholder).unwrap().page_ref, None);
            forget_page_body_backfill(&mut session);
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        let block = reopened
            .document
            .block(placeholder)
            .expect("the placeholder row survives");
        assert_eq!(block.kind, BlockKind::Page);
        assert_eq!(block.page_ref, Some(child));
        assert_eq!(
            reopened
                .document
                .page_blocks(parent)
                .iter()
                .filter(|block| block.kind == BlockKind::Page)
                .count(),
            1,
            "the repair fills the placeholder instead of adding a second row"
        );
        Ok(())
    }

    #[test]
    fn page_duplication_remaps_nested_blocks_and_preserves_content() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-duplicate");
        let path = scratch.path().join("test.db");
        let source_page;
        let duplicate_page;
        {
            let mut session = Session::open(&path)?;
            source_page = session.page.id;
            let root_id = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id: root_id,
                kind: BlockKind::Toggle,
            });
            session.replace(root_id, "Root title".into(), false);
            session.set_link(root_id, 0, 4, "https://example.com".into());
            let mut child = session.document.block(root_id).unwrap().clone();
            child.id = session.document.alloc_block_id();
            child.page = source_page;
            child.parent = Some(root_id);
            child.order = OrderKey::between(Some(child.order), None).unwrap();
            child.kind = BlockKind::Paragraph;
            child.text = "Nested child".into();
            child.marks.clear();
            session
                .document
                .apply(&[Change::BlockInserted(child.clone())]);
            session
                .persistence
                .record(vec![Change::BlockInserted(child)]);

            duplicate_page = session.duplicate_page(source_page).unwrap();
            assert_ne!(source_page, duplicate_page);
            assert_eq!(session.page.title, "未命名 副本");
            let copies = session.blocks();
            assert_eq!(copies.len(), 2);
            assert_eq!(copies[0].text, "Root title");
            assert_eq!(copies[0].kind, BlockKind::Toggle);
            assert_eq!(copies[0].marks[0].url, "https://example.com");
            assert_ne!(copies[0].id, root_id);
            assert_eq!(copies[1].text, "Nested child");
            assert_eq!(copies[1].parent, Some(copies[0].id));
            assert_ne!(copies[1].parent, Some(root_id));
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let copies = reopened.document.page_blocks(duplicate_page);
        assert_eq!(copies.len(), 2);
        assert_eq!(copies[1].parent, Some(copies[0].id));
        assert_eq!(copies[0].marks[0].url, "https://example.com");
        Ok(())
    }

    #[test]
    fn nested_block_duplicate_copies_its_subtree_as_one_undo_step() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-block-duplicate");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let root_id = session.blocks()[0].id;
        session.execute(Command::SetBlockType {
            id: root_id,
            kind: BlockKind::Toggle,
        });
        session.replace(root_id, "Toggle".into(), false);
        let mut child = session.document.block(root_id).unwrap().clone();
        child.id = session.document.alloc_block_id();
        child.parent = Some(root_id);
        child.order = OrderKey::between(Some(child.order), None).unwrap();
        child.kind = BlockKind::Paragraph;
        child.text = "Nested".into();
        child.marks.clear();
        let child_id = child.id;
        session
            .document
            .apply(&[Change::BlockInserted(child.clone())]);
        session
            .persistence
            .record(vec![Change::BlockInserted(child)]);

        let copy_id = session.duplicate_block(root_id).unwrap();
        let copied_root = session.document.block(copy_id).unwrap();
        assert_eq!(copied_root.kind, BlockKind::Toggle);
        assert!(!copied_root.folded);
        let copied_child = session
            .blocks()
            .iter()
            .find(|block| block.parent == Some(copy_id))
            .unwrap();
        assert_eq!(copied_child.text, "Nested");
        assert_ne!(
            copied_child.id,
            session.document.block(child_id).unwrap().id
        );

        session.undo();
        assert!(session.document.block(copy_id).is_none());
        assert_eq!(session.blocks().len(), 2);
        session.redo();
        assert_eq!(session.blocks().len(), 4);
        assert_eq!(
            session
                .blocks()
                .iter()
                .find(|block| block.parent == Some(copy_id))
                .unwrap()
                .text,
            "Nested"
        );
        Ok(())
    }

    #[test]
    fn internal_block_clipboard_pastes_formatted_subtree_as_one_undoable_forest() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-block-clipboard");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let root = session.blocks()[0].id;
        session.execute(Command::SetBlockType {
            id: root,
            kind: BlockKind::Toggle,
        });
        session.replace(root, "复制的标题".into(), false);
        session.execute(Command::ToggleMark {
            id: root,
            start: 0,
            end: "复制".len(),
            kind: MarkKind::Bold,
            url: String::new(),
            date: None,
        });
        let child = Block {
            id: session.document.alloc_block_id(),
            page: session.page.id,
            order: OrderKey::between(Some(session.document.block(root).unwrap().order), None)
                .unwrap(),
            parent: Some(root),
            kind: BlockKind::Paragraph,
            text: "子块内容".into(),
            checked: false,
            marks: Vec::new(),
            color: ColorKind::Default,
            background: ColorKind::Default,
            page_ref: None,
            folded: false,
            attachment: None,
            img_percent: 100,
            columns: 0,
            lang: Lang::Plain,
            db_ref: None,
            sync_ref: None,
        };
        session
            .document
            .apply(&[Change::BlockInserted(child.clone())]);
        session
            .persistence
            .record(vec![Change::BlockInserted(child)]);
        let copied = session.copy_block_forest(root).unwrap();
        let (pasted, pasted_kind) = session.paste_block_forest(root, &copied).unwrap();
        let pasted_root = session.document.block(pasted).unwrap();
        assert_ne!(pasted, root);
        assert_eq!(pasted_root.kind, BlockKind::Toggle);
        assert_eq!(pasted_kind, BlockKind::Toggle);
        assert_eq!(pasted_root.text, "复制的标题");
        assert_eq!(pasted_root.marks.len(), 1);
        let pasted_child = session
            .blocks()
            .iter()
            .find(|block| block.parent == Some(pasted))
            .unwrap();
        assert_eq!(pasted_child.text, "子块内容");
        assert_ne!(pasted_child.id, session.blocks()[1].id);
        session.undo();
        assert!(session.document.block(pasted).is_none());
        assert_eq!(session.blocks().len(), 2);
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.blocks().len(), 2);
        assert_eq!(reopened.document.block(root).unwrap().marks.len(), 1);
        Ok(())
    }

    #[test]
    fn markdown_structure_paste_preserves_marks_checked_state_and_undoes_atomically() -> Result<()>
    {
        let scratch = quire_core::testing::ScratchDir::new("gpui-markdown-paste");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let anchor = session.blocks()[0].id;
        let source = "**加粗内容**\n- [x] 完成项\n```rs\nfn main() {}\n```";
        let parsed =
            quire_core::services::import_service::parse_if_block_structure(source).unwrap();
        assert_eq!(parsed.len(), 3);
        let inserted = session.paste_block_structure(anchor, &parsed).unwrap();
        assert_eq!(inserted.len(), 3);
        let blocks = session.blocks();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].text, "加粗内容");
        assert!(
            blocks[0]
                .marks
                .iter()
                .any(|mark| mark.kind == MarkKind::Bold)
        );
        assert_eq!(blocks[1].kind, BlockKind::Todo);
        assert!(blocks[1].checked);
        assert_eq!(blocks[2].kind, BlockKind::Code);
        assert_eq!(blocks[2].lang, Lang::Rust);
        assert_eq!(blocks[2].text, "fn main() {}");
        session.undo();
        assert_eq!(session.blocks().len(), 1);
        assert_eq!(session.blocks()[0].kind, BlockKind::Paragraph);
        assert!(session.blocks()[0].text.is_empty());
        session.replace(anchor, "锚点正文".into(), true);
        let inserted = session.paste_block_structure(anchor, &parsed).unwrap();
        assert_eq!(session.blocks().len(), 4);
        assert_eq!(session.blocks()[0].text, "锚点正文");
        assert_eq!(session.blocks()[1].id, inserted[0]);
        assert_eq!(session.blocks()[2].id, inserted[1]);
        assert_eq!(session.blocks()[3].id, inserted[2]);
        session.undo();
        assert_eq!(session.blocks().len(), 1);
        assert_eq!(session.blocks()[0].text, "锚点正文");
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.blocks().len(), 1);
        assert_eq!(reopened.blocks()[0].text, "锚点正文");
        Ok(())
    }

    #[test]
    fn clipboard_image_import_uses_isolated_attachment_store_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-clipboard-image");
        let path = scratch.path().join("test.db");
        let mut session = Session::open(&path)?;
        let anchor = session.blocks()[0].id;
        let image = session.import_clipboard_image(
            anchor,
            include_bytes!("../vendor/gpui-0.2.2/examples/image/app-icon.png"),
        )?;
        let block = session.document.block(image).unwrap();
        assert_eq!(block.kind, BlockKind::Image);
        let attachment = block.attachment.unwrap();
        assert!(session.attachment_path(attachment).unwrap().exists());
        session.execute(Command::SetImageWidth {
            id: image,
            percent: 25,
        });
        assert_eq!(session.document.block(image).unwrap().img_percent, 25);
        session.undo();
        assert_eq!(session.document.block(image).unwrap().img_percent, 100);
        session.redo();
        assert_eq!(session.document.block(image).unwrap().img_percent, 25);
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        let image = reopened.document.block(image).unwrap();
        assert_eq!(image.kind, BlockKind::Image);
        assert_eq!(image.attachment, Some(attachment));
        assert_eq!(image.img_percent, 25);
        assert!(reopened.attachment_path(attachment).unwrap().exists());
        Ok(())
    }

    #[test]
    fn embed_address_is_editable_undoable_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-embed-address");
        let path = scratch.path().join("test.db");
        let id;
        {
            let mut session = Session::open(&path)?;
            id = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id,
                kind: BlockKind::Embed,
            });
            assert!(session.editable(id));
            session.replace(id, "https://old.example/watch".into(), true);
            session.replace(id, "https://new.example/watch?v=1".into(), true);
            assert_eq!(
                session.document.block(id).unwrap().text,
                "https://new.example/watch?v=1"
            );
            session.undo();
            assert_eq!(
                session.document.block(id).unwrap().text,
                "https://old.example/watch"
            );
            session.redo();
            assert_eq!(
                session.document.block(id).unwrap().text,
                "https://new.example/watch?v=1"
            );
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let block = reopened.document.block(id).unwrap();
        assert_eq!(block.kind, BlockKind::Embed);
        assert_eq!(block.text, "https://new.example/watch?v=1");
        Ok(())
    }

    #[test]
    fn math_source_is_editable_undoable_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-math-source");
        let path = scratch.path().join("test.db");
        let id;
        {
            let mut session = Session::open(&path)?;
            id = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id,
                kind: BlockKind::Math,
            });
            assert!(session.editable(id));
            session.replace(id, r"\frac{a}{b}".into(), true);
            session.replace(id, r"\sum_{n=1}^{10} n".into(), true);
            assert_eq!(
                session.document.block(id).unwrap().text,
                r"\sum_{n=1}^{10} n"
            );
            session.undo();
            assert_eq!(session.document.block(id).unwrap().text, r"\frac{a}{b}");
            session.redo();
            assert_eq!(
                session.document.block(id).unwrap().text,
                r"\sum_{n=1}^{10} n"
            );
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let block = reopened.document.block(id).unwrap();
        assert_eq!(block.kind, BlockKind::Math);
        assert_eq!(block.text, r"\sum_{n=1}^{10} n");
        Ok(())
    }

    #[test]
    fn converting_a_block_to_image_preserves_its_id_and_is_undoable() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-convert-block-to-image");
        let path = scratch.path().join("test.db");
        let source = scratch.path().join("source.png");
        std::fs::write(
            &source,
            include_bytes!("../vendor/gpui-0.2.2/examples/image/app-icon.png"),
        )?;
        let id;
        let attachment;
        {
            let mut session = Session::open(&path)?;
            id = session.blocks()[0].id;
            session.replace(id, "/图片 turn this block into an image".into(), true);
            session.convert_block_to_attachment(
                id,
                &source,
                true,
                Some("turn this block into an image".into()),
            )?;
            let image = session.document.block(id).unwrap();
            assert_eq!(image.kind, BlockKind::Image);
            assert_eq!(image.id, id);
            assert_eq!(image.text, "source");
            attachment = image.attachment.unwrap();
            assert!(session.attachment_path(attachment).unwrap().exists());

            session.undo();
            let restored = session.document.block(id).unwrap();
            assert_eq!(restored.kind, BlockKind::Paragraph);
            assert_eq!(restored.text, "/图片 turn this block into an image");
            assert_eq!(restored.attachment, None);

            session.redo();
            assert_eq!(session.document.block(id).unwrap().kind, BlockKind::Image);
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let image = reopened.document.block(id).unwrap();
        assert_eq!(image.kind, BlockKind::Image);
        assert_eq!(image.attachment, Some(attachment));
        assert!(reopened.attachment_path(attachment).unwrap().exists());
        Ok(())
    }

    #[test]
    fn converting_a_block_to_file_preserves_its_id_and_is_undoable() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-convert-block-to-file");
        let path = scratch.path().join("test.db");
        let source = scratch.path().join("source.txt");
        std::fs::write(&source, "attachment contents")?;
        let id;
        let attachment;
        {
            let mut session = Session::open(&path)?;
            id = session.blocks()[0].id;
            session.replace(id, "turn this block into a file".into(), true);
            session.convert_block_to_attachment(id, &source, false, None)?;
            let file = session.document.block(id).unwrap();
            assert_eq!(file.kind, BlockKind::File);
            assert_eq!(file.id, id);
            assert_eq!(file.text, "source.txt");
            attachment = file.attachment.unwrap();
            assert!(session.attachment_path(attachment).unwrap().exists());

            session.undo();
            let restored = session.document.block(id).unwrap();
            assert_eq!(restored.kind, BlockKind::Paragraph);
            assert_eq!(restored.text, "turn this block into a file");
            assert_eq!(restored.attachment, None);

            session.redo();
            assert_eq!(session.document.block(id).unwrap().kind, BlockKind::File);
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        let file = reopened.document.block(id).unwrap();
        assert_eq!(file.kind, BlockKind::File);
        assert_eq!(file.attachment, Some(attachment));
        assert!(reopened.attachment_path(attachment).unwrap().exists());
        Ok(())
    }

    #[test]
    fn cross_page_block_move_is_atomic_undoable_and_persistent() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-block-move-page");
        let path = scratch.path().join("test.db");
        let source_page;
        let target_page;
        let locked_page;
        let block_id;
        let child_id;
        {
            let mut session = Session::open(&path)?;
            source_page = session.page.id;
            block_id = session.blocks()[0].id;
            session.execute(Command::SetBlockType {
                id: block_id,
                kind: BlockKind::Toggle,
            });
            session.replace(block_id, "Move me".into(), false);
            let mut child = session.document.block(block_id).unwrap().clone();
            child.id = session.document.alloc_block_id();
            child.parent = Some(block_id);
            child.order = OrderKey::between(Some(child.order), None).unwrap();
            child.kind = BlockKind::Paragraph;
            child.text = "Nested content".into();
            child.marks.clear();
            child_id = child.id;
            session
                .document
                .apply(&[Change::BlockInserted(child.clone())]);
            session
                .persistence
                .record(vec![Change::BlockInserted(child)]);
            locked_page = session.import_markdown("Read-only destination".into(), "Locked target");
            session.set_page_locked(true);
            assert!(session.select_page(source_page));
            assert!(!session.move_block_to_page(block_id, locked_page));
            assert_eq!(session.document.block(block_id).unwrap().page, source_page);
            target_page = session.import_markdown("Destination".into(), "Existing target text");
            assert!(session.select_page(source_page));
            assert!(session.move_block_to_page(block_id, target_page));
            assert_eq!(session.document.block(block_id).unwrap().page, target_page);
            assert_eq!(session.document.block(child_id).unwrap().page, target_page);
            assert_eq!(
                session.document.block(child_id).unwrap().parent,
                Some(block_id)
            );
            assert!(session.document.page_blocks(source_page).is_empty());

            session.undo();
            assert_eq!(session.document.block(block_id).unwrap().page, source_page);
            assert_eq!(session.document.block(child_id).unwrap().page, source_page);
            assert_eq!(session.document.page_blocks(source_page)[0].text, "Move me");
            assert_eq!(session.document.page_blocks(target_page).len(), 1);

            session.redo();
            assert_eq!(session.document.block(block_id).unwrap().page, target_page);
            assert_eq!(session.document.block(child_id).unwrap().page, target_page);
            assert_eq!(
                session.document.block(child_id).unwrap().parent,
                Some(block_id)
            );
            let target_blocks = session.document.page_blocks(target_page);
            assert_eq!(target_blocks.len(), 3);
            assert_eq!(target_blocks[1].id, block_id);
            assert_eq!(target_blocks[2].id, child_id);
            assert!(session.select_page(source_page));
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        assert_eq!(reopened.document.block(block_id).unwrap().page, target_page);
        assert_eq!(reopened.document.block(child_id).unwrap().page, target_page);
        assert_eq!(
            reopened.document.block(child_id).unwrap().parent,
            Some(block_id)
        );
        assert_eq!(reopened.document.page_blocks(source_page).len(), 1);
        assert!(
            reopened
                .document
                .page_blocks(target_page)
                .iter()
                .any(|block| block.id == block_id && block.text == "Move me")
        );
        Ok(())
    }

    #[test]
    fn block_drag_reorder_validates_landing_and_is_undoable_and_persistent() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-block-drag-reorder");
        let path = scratch.path().join("test.db");
        let page;
        let original_order;
        {
            let mut session = Session::open(&path)?;
            page = session.page.id;
            for text in ["拖动目标一", "拖动目标二", "拖动来源"] {
                session.execute(Command::AppendBlock {
                    kind: BlockKind::Paragraph,
                    text: text.into(),
                });
            }
            original_order = session
                .blocks()
                .iter()
                .map(|block| block.id)
                .collect::<Vec<_>>();
            let dragged = *original_order.last().unwrap();
            assert!(session.can_move_block_to(dragged, 0));
            let after_dragged = original_order[0];
            assert!(session.can_move_block_to(after_dragged, 2));
            assert!(!session.can_move_block_to(dragged, usize::MAX));

            // The lower half of the second row targets the flat slot after it.
            session.execute(Command::MoveBlockTo {
                id: after_dragged,
                index: 2,
            });
            assert_eq!(session.blocks()[1].id, after_dragged);
            session.undo();
            assert_eq!(
                session
                    .blocks()
                    .iter()
                    .map(|block| block.id)
                    .collect::<Vec<_>>(),
                original_order
            );

            session.execute(Command::MoveBlockTo {
                id: dragged,
                index: 0,
            });
            assert_eq!(session.blocks()[0].id, dragged);
            session.undo();
            assert_eq!(
                session
                    .blocks()
                    .iter()
                    .map(|block| block.id)
                    .collect::<Vec<_>>(),
                original_order
            );
            session.redo();
            assert_eq!(session.blocks()[0].id, dragged);
            session.persistence.force_flush()?;
        }

        let reopened = Session::open(&path)?;
        assert_eq!(reopened.page.id, page);
        assert_eq!(
            reopened.blocks()[0].text,
            "拖动来源",
            "the final drag order must survive reopening"
        );
        Ok(())
    }

    #[test]
    fn organizer_bin_purge_and_empty_are_undoable_and_persist() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-organizer-bin-purge");
        let path = scratch.path().join("test.db");
        let (note_a, note_b, task_a, task_b);
        {
            let mut session = Session::open(&path)?;
            note_a = session.create_note();
            note_b = session.create_note();
            task_a = session.create_task("第一项".into());
            task_b = session.create_task("第二项".into());
            assert!(session.set_note_trashed(note_a, true));
            assert!(session.set_note_trashed(note_b, true));
            assert!(session.set_task_trashed(task_a, true));
            assert!(session.set_task_trashed(task_b, true));

            assert!(session.purge_organizer_note(note_a));
            assert!(session.organizer.note(note_a).is_none());
            assert!(session.undo_organizer());
            assert!(session.organizer.note(note_a).unwrap().is_trashed());
            assert!(session.redo_organizer());
            assert!(session.organizer.note(note_a).is_none());
            assert!(session.undo_organizer());

            assert_eq!(session.empty_organizer_bin(false), 2);
            assert!(session.organizer.trashed_notes().next().is_none());
            assert_eq!(session.organizer.trashed_tasks().count(), 2);
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.trashed_notes().count(), 2);

            assert!(session.purge_organizer_task(task_a));
            assert!(session.organizer.task(task_a).is_none());
            assert!(session.undo_organizer());
            assert!(session.organizer.task(task_a).unwrap().is_trashed());
            assert!(session.redo_organizer());
            assert!(session.organizer.task(task_a).is_none());
            assert!(session.undo_organizer());

            assert_eq!(session.empty_organizer_bin(true), 2);
            assert!(session.organizer.trashed_tasks().next().is_none());
            assert!(session.undo_organizer());
            assert_eq!(session.organizer.trashed_tasks().count(), 2);
            assert_eq!(session.empty_organizer_bin(true), 2);
            assert!(session.organizer.trashed_tasks().next().is_none());
            session.persistence.force_flush()?;
        }
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.organizer.trashed_notes().count(), 2);
        assert!(reopened.organizer.trashed_tasks().next().is_none());
        assert!(reopened.organizer.task(task_a).is_none());
        assert!(reopened.organizer.task(task_b).is_none());
        Ok(())
    }

    #[test]
    fn page_versions_save_diff_restore_undo_delete_and_reopen() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-page-versions");
        let path = scratch.path().join("versions.db");
        let mut session = Session::open(&path)?;
        let page = session.page.id;
        let block = session.blocks()[0].id;
        session.replace(block, "before snapshot".into(), true);
        let label = session.save_page_version(page, "before edit")?;
        assert_eq!(label, "before edit");
        let created = session.page_versions(page)[0].0;

        session.replace(block, "after snapshot".into(), true);
        let diff = session.version_diff(page, created)?;
        assert_eq!(diff.len(), 2);
        assert_eq!(session.restore_page_version(page, created)?, 1);
        assert_eq!(session.blocks()[0].text, "before snapshot");
        session.undo();
        assert_eq!(session.blocks()[0].text, "after snapshot");

        let deleted = session.delete_page_version(page, created)?;
        assert_eq!(deleted, "before edit");
        assert!(session.page_versions(page).is_empty());
        drop(session);

        let reopened = Session::open(&path)?;
        assert!(reopened.page_versions(page).is_empty());
        assert!(!quire_core::storage::versions::path_for(&path, page.0 as i64, created).exists());
        Ok(())
    }

    #[test]
    fn batch_block_move_is_one_undo_step_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-batch-move");
        let path = scratch.path().join("batch.db");
        let (source_page, target, roots, child) = {
            let mut s = Session::open(&path)?;
            let source_page = s.page.id;
            // create_page switches the current page; go back before seeding.
            let target = s.create_page(None);
            assert!(s.select_page(source_page));
            for text in ["一", "二", "三", "四"] {
                s.execute(Command::AppendBlock {
                    kind: BlockKind::Paragraph,
                    text: text.into(),
                });
            }
            let blocks = s.blocks();
            let (a, b, d) = (
                blocks[blocks.len() - 4].id,
                blocks[blocks.len() - 3].id,
                blocks[blocks.len() - 1].id,
            );
            // "二" becomes a child of "一": selecting both must move one subtree.
            s.execute(Command::SetBlockType {
                id: a,
                kind: BlockKind::Bullet,
            });
            s.execute(Command::SetBlockType {
                id: b,
                kind: BlockKind::Bullet,
            });
            s.execute(Command::IndentList { id: b });
            let moved = s.move_blocks_to_page(&[a, b, d], target);
            assert_eq!(moved, 2, "the child rides along instead of moving twice");
            let target_blocks = s.document.page_blocks(target);
            let target_ids: Vec<u64> = target_blocks.iter().map(|block| block.id.0).collect();
            assert!(target_ids.contains(&a.0) && target_ids.contains(&d.0));
            assert!(
                s.document
                    .block(b)
                    .is_some_and(|block| block.parent == Some(a))
            );
            assert!(
                s.blocks()
                    .iter()
                    .all(|block| block.id != a && block.id != d)
            );
            s.undo();
            assert!(s.blocks().iter().any(|block| block.id == a));
            assert!(
                s.document
                    .block(b)
                    .is_some_and(|block| block.parent == Some(a))
            );
            s.redo();
            assert!(s.blocks().iter().all(|block| block.id != a));
            s.persistence.force_flush()?;
            (source_page, target, [a, d], b)
        };
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.page.id, source_page);
        let target_blocks = reopened.document.page_blocks(target);
        let target_ids: Vec<u64> = target_blocks.iter().map(|block| block.id.0).collect();
        assert!(roots.iter().all(|id| target_ids.contains(&id.0)));
        assert!(
            reopened
                .document
                .block(child)
                .is_some_and(|block| block.page == target)
        );
        Ok(())
    }

    fn titles(session: &Session) -> Vec<String> {
        session
            .pages
            .iter()
            .filter(|page| !page.template)
            .map(|page| page.title.clone())
            .collect()
    }

    #[test]
    fn import_library_adds_the_other_librarys_pages_and_keeps_its_own() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-import-library");
        let target = scratch.path().join("target.db");
        let source = scratch.path().join("source.db");
        {
            let mut session = Session::open(&target)?;
            session.import_markdown("当前库的一页".into(), "旧版看不到的正文".into());
            session.persistence.force_flush()?;
        }
        let source_titles = {
            let mut session = Session::open(&source)?;
            session.import_markdown("旧版的一页".into(), "水电\n阿萨德啊".into());
            session.persistence.force_flush()?;
            titles(&session)
        };
        let mut session = Session::open(&target)?;
        let before = titles(&session);
        let report = session.import_library(&source)?;
        // The libraries both carry a freshly seeded 「未命名」 page, and the merge
        // converges rows the two sides agree on, so a page count is not the
        // invariant — every source *title* ending up in the target is.
        assert_eq!(
            report.pages_after - report.pages_before,
            report.imported_pages.len(),
            "the report's own arithmetic must be consistent: {report:?}"
        );
        let after = titles(&session);
        for title in &before {
            assert!(after.contains(title), "the target lost {title}: {after:?}");
        }
        for title in &source_titles {
            assert!(
                after.contains(title),
                "the source's {title} did not arrive: {after:?}"
            );
        }
        assert!(
            report.imported_pages.contains(&"旧版的一页".to_owned()),
            "{:?}",
            report.imported_pages
        );
        let imported = session
            .pages
            .iter()
            .find(|page| page.title == "旧版的一页")
            .context("imported page must be listed")?
            .id;
        assert!(
            session
                .document
                .page_blocks(imported)
                .iter()
                .any(|block| block.text.contains("水电")),
            "the imported body must arrive with its blocks"
        );
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&target)?;
        assert!(
            titles(&reopened).contains(&"旧版的一页".to_owned()),
            "the import has to survive the process: {:?}",
            titles(&reopened)
        );
        Ok(())
    }

    /// The legacy desktop seeds the same built-in template pages, under its own
    /// settings key — so a GPUI open that only asks "did *I* seed this library"
    /// adds a second copy of every preset beside the pages the user already
    /// has. That is exactly what the first open of the shared library does, so
    /// the seed answers per preset: create the ones this library lacks, leave
    /// the ones it names alone, even when this build has never run on it.
    #[test]
    fn builtin_templates_seed_only_the_presets_a_library_does_not_have() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-template-seed");
        let path = scratch.path().join("quire.db");
        let built_ins = quire_core::core::template::PRESETS.len();
        {
            let mut session = Session::open(&path)?;
            assert_eq!(session.templates().len(), built_ins, "a new library seeds");
            // Stand in for the other Quire's library: its own key says the
            // presets are already there, GPUI's key has never been written.
            session.set_setting("gpui.templates-seeded-v1", "false");
            session.persistence.force_flush()?;
        }
        let template_titles = |session: &Session| -> Vec<String> {
            session
                .templates()
                .iter()
                .map(|page| page.title.clone())
                .collect()
        };
        let mut session = Session::open(&path)?;
        let titles = template_titles(&session);
        assert_eq!(titles.len(), built_ins, "no preset may double: {titles:?}");
        let mut unique = titles.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            titles.len(),
            "template titles must stay unique: {titles:?}"
        );

        // And the per-preset check must not become a blanket skip: delete one
        // preset and the next open puts that one back.
        let lost = session.templates()[0].clone();
        assert!(
            session.delete_template(lost.id),
            "the fixture must be able to drop a preset"
        );
        session.set_setting("gpui.templates-seeded-v1", "false");
        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        let titles = template_titles(&reopened);
        assert_eq!(
            titles.len(),
            built_ins,
            "the missing preset returns: {titles:?}"
        );
        assert!(
            titles.contains(&lost.title),
            "the preset that was deleted by title must come back: {titles:?}"
        );
        Ok(())
    }

    /// Notes and tasks are keyed by their uuid in the merge, not by the integer
    /// id each device counts up on its own — so the note both libraries mint as
    /// id 1 must arrive as two rows rather than overwrite each other.
    #[test]
    fn import_library_keeps_both_libraries_organizer_rows() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-import-organizer");
        let target = scratch.path().join("target.db");
        let source = scratch.path().join("source.db");
        {
            let mut session = Session::open(&target)?;
            let note = session.create_note();
            assert!(session.update_note_content(note, "本库的笔记".into(), String::new()));
            session.create_task("本库的任务".into());
            session.persistence.force_flush()?;
        }
        {
            let mut session = Session::open(&source)?;
            let note = session.create_note();
            assert!(session.update_note_content(note, "旧版的笔记".into(), String::new()));
            session.create_task("旧版的任务".into());
            session.persistence.force_flush()?;
        }
        let mut session = Session::open(&target)?;
        let report = session.import_library(&source)?;
        assert_eq!(report.notes_before + 1, report.notes_after, "{report:?}");
        assert_eq!(report.tasks_before + 1, report.tasks_after, "{report:?}");
        let notes: Vec<String> = session
            .organizer
            .live_notes()
            .map(|note| note.title.clone())
            .collect();
        assert!(notes.contains(&"本库的笔记".to_owned()), "{notes:?}");
        assert!(notes.contains(&"旧版的笔记".to_owned()), "{notes:?}");
        Ok(())
    }

    #[test]
    fn import_library_refuses_the_current_library_and_a_missing_source() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-import-refusals");
        let target = scratch.path().join("target.db");
        let mut session = Session::open(&target)?;
        let error = session
            .import_library(&target)
            .err()
            .context("merging a library into itself must be refused")?;
        assert!(error.to_string().contains("导入源就是当前库"), "{error}");
        let error = session
            .import_library(&scratch.path().join("nowhere.db"))
            .err()
            .context("a source that is not a file must be refused")?;
        assert!(error.to_string().contains("导入源不存在"), "{error}");
        assert!(
            titles(&session).contains(&"未命名".to_owned()),
            "a refused import must not touch the target"
        );
        Ok(())
    }

    /// One library, one writer: the legacy desktop honours no lock file of
    /// ours, so the WAL's `-shm` handle is what says a connection is attached.
    /// `SqliteRepository::open` stands in for that other process — it holds a
    /// connection without taking `<db>.gpui.lock`, exactly like the old app.
    #[test]
    fn a_library_another_connection_has_attached_is_refused_until_it_releases() -> Result<()> {
        if !cfg!(windows) {
            // The probe asks Windows for the `-shm` handle exclusively; other
            // platforms have no sharing modes to test against.
            return Ok(());
        }
        let scratch = quire_core::testing::ScratchDir::new("gpui-shm-guard");
        let path = scratch.path().join("shared.db");
        Session::open(&path)?.persistence.force_flush()?;
        let holder = SqliteRepository::open(&path)?;
        let error = Session::open(&path)
            .err()
            .context("a second writer opened the library while another connection held it")?;
        assert!(
            error
                .to_string()
                .contains("旧版 Quire 桌面端正打开着这个库"),
            "wrong refusal: {error}"
        );
        drop(holder);
        assert!(
            Session::open(&path).is_ok(),
            "a released library must open again"
        );
        Ok(())
    }

    #[test]
    fn converting_notes_to_tasks_is_one_organizer_undo_step_and_persists() -> Result<()> {
        let scratch = quire_core::testing::ScratchDir::new("gpui-convert-notes");
        let path = scratch.path().join("convert.db");
        let mut session = Session::open(&path)?;
        let first =
            session.create_note_with_content("买牛奶".into(), "两盒".into(), vec!["生活".into()]);
        let second = session.create_note_with_content(
            String::new(),
            "# 交房租\n月底前".into(),
            vec!["账单".into(), "本月".into()],
        );
        let before_tasks = session.organizer.tasks.len();

        let task_ids = session.convert_notes_to_tasks(&[first, second, first]);
        assert_eq!(task_ids.len(), 2, "a duplicate selection makes one task");
        assert_eq!(
            session.organizer.tasks.len(),
            before_tasks + 2,
            "both notes become one Inbox task each"
        );
        let tasks = task_ids
            .iter()
            .map(|id| session.organizer.task(*id).cloned().expect("new task"))
            .collect::<Vec<_>>();
        assert_eq!(tasks[0].title, "买牛奶");
        assert_eq!(tasks[0].notes, "两盒");
        assert_eq!(tasks[0].tags, ["生活"]);
        assert_eq!(
            tasks[1].title, "交房租",
            "the first body line is the fallback title"
        );
        assert_eq!(tasks[1].notes, "# 交房租\n月底前");
        assert_eq!(tasks[1].tags, ["账单", "本月"]);
        assert!(
            tasks
                .iter()
                .all(|task| task.list == ListId::INBOX && !task.done)
        );
        assert!(
            session
                .organizer
                .note(first)
                .is_some_and(|note| note.is_trashed())
                && session
                    .organizer
                    .note(second)
                    .is_some_and(|note| note.is_trashed()),
            "the source notes move to the trash in the same batch"
        );

        assert!(session.undo_organizer());
        assert!(
            session
                .organizer
                .note(first)
                .is_some_and(|note| !note.is_trashed())
                && session
                    .organizer
                    .note(second)
                    .is_some_and(|note| !note.is_trashed()),
            "one undo restores every source note"
        );
        assert_eq!(
            session.organizer.tasks.len(),
            before_tasks,
            "the same undo removes every task the conversion made"
        );
        assert!(session.redo_organizer());
        assert_eq!(session.organizer.tasks.len(), before_tasks + 2);
        assert!(
            session
                .organizer
                .note(first)
                .is_some_and(|note| note.is_trashed())
        );

        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        assert_eq!(reopened.organizer.tasks.len(), before_tasks + 2);
        assert!(
            reopened
                .organizer
                .note(first)
                .is_some_and(|note| note.is_trashed())
        );
        assert_eq!(
            reopened
                .organizer
                .task(task_ids[1])
                .map(|task| (task.title.as_str(), task.notes.as_str())),
            Some(("交房租", "# 交房租\n月底前")),
            "the converted task and its full body survive a reopen"
        );
        Ok(())
    }

    #[test]
    fn board_node_pages_and_rebinding_preserve_identity_edges_and_parent() -> Result<()> {
        use quire_core::core::board::BoardShape;

        let scratch = quire_core::testing::ScratchDir::new("gpui-board-node-pages");
        let path = scratch.path().join("board.db");
        let mut session = Session::open(&path)?;
        let owner = session.create_board_page(None);
        let board = session.boards.board_for_page(owner).unwrap().uuid.clone();

        let first = session
            .create_board_node_page(&board, "节点一".into(), BoardShape::Rectangle)
            .expect("a node page is created on the board's owner");
        let second = session
            .create_board_node_page(&board, String::new(), BoardShape::Circle)
            .expect("an empty title falls back to 新节点");
        assert_eq!(
            session.page.id, owner,
            "creating a node page must return to the board"
        );
        assert_eq!(
            session
                .pages
                .iter()
                .find(|page| page.id == first)
                .map(|page| (page.title.as_str(), page.parent)),
            Some(("节点一", Some(owner)))
        );
        assert_eq!(
            session
                .pages
                .iter()
                .find(|page| page.id == second)
                .map(|page| (page.title.as_str(), page.parent)),
            Some(("新节点", Some(owner)))
        );

        let node_pair = session
            .boards
            .board(&board)
            .unwrap()
            .nodes
            .iter()
            .map(|node| node.uuid.clone())
            .collect::<Vec<_>>();
        assert_eq!(node_pair.len(), 2);
        assert!(session.board_set_edge(&board, &node_pair[0], &node_pair[1], true, true));
        let first_node = session
            .boards
            .board(&board)
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.page == first)
            .cloned()
            .unwrap();

        let target = session.create_page(None);
        assert!(session.select_page(owner));
        assert!(session.board_set_node_page(&board, &first_node.uuid, target));
        let rebound = session.boards.board(&board).unwrap().clone();
        let node = rebound
            .nodes
            .iter()
            .find(|node| node.uuid == first_node.uuid)
            .unwrap();
        assert_eq!(node.page, target);
        assert_eq!(
            (node.shape, node.col, node.row),
            (first_node.shape, first_node.col, first_node.row)
        );
        assert_eq!(rebound.edges.len(), 1, "the edge survives a rebind");
        assert!(
            !session.board_set_node_page(&board, &node_pair[1], target),
            "a page may occur only once on a board"
        );

        session.persistence.force_flush()?;
        drop(session);
        let reopened = Session::open(&path)?;
        let board = reopened.boards.board_for_page(owner).unwrap();
        assert_eq!(board.edges.len(), 1);
        assert_eq!(
            board
                .nodes
                .iter()
                .find(|node| node.uuid == first_node.uuid)
                .map(|node| node.page),
            Some(target)
        );
        assert_eq!(
            reopened
                .pages
                .iter()
                .find(|page| page.id == first)
                .and_then(|page| page.parent),
            Some(owner)
        );
        Ok(())
    }

    #[test]
    fn duplicating_a_board_page_copies_its_kind_and_canvas() -> Result<()> {
        use quire_core::core::board::BoardShape;

        let scratch = quire_core::testing::ScratchDir::new("gpui-board-duplicate");
        let mut session = Session::open(&scratch.path().join("board.db"))?;
        let owner = session.create_board_page(None);
        let board = session.boards.board_for_page(owner).unwrap().uuid.clone();
        let first = session.create_page(None);
        let second = session.create_page(None);
        assert!(session.select_page(owner));
        assert!(session.board_add_node(&board, first, BoardShape::Rectangle));
        assert!(session.board_add_node(&board, second, BoardShape::Circle));
        let nodes = session.boards.board(&board).unwrap().nodes.clone();
        assert!(session.board_set_edge(&board, &nodes[0].uuid, &nodes[1].uuid, true, false,));

        let copy = session.duplicate_page(owner).expect("board page copy");
        let copy_page = session.pages.iter().find(|page| page.id == copy).unwrap();
        assert!(
            copy_page.kind.is_board(),
            "the copy is a board, not a document"
        );
        let copied = session.boards.board_for_page(copy).expect("copied board");
        assert_eq!(
            (copied.nodes.len(), copied.edges.len()),
            (2, 1),
            "nodes and the edge copied with the board page"
        );
        assert_ne!(copied.uuid, board);
        assert!(
            copied
                .nodes
                .iter()
                .all(|node| nodes.iter().all(|source| source.uuid != node.uuid)),
            "duplicated nodes keep their own identities"
        );
        assert_eq!(
            copied
                .nodes
                .iter()
                .map(|node| (node.page, node.shape, node.col, node.row))
                .collect::<Vec<_>>(),
            nodes
                .iter()
                .map(|node| (node.page, node.shape, node.col, node.row))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            session.boards.board_for_page(owner).unwrap().nodes.len(),
            2,
            "the source board is untouched"
        );
        Ok(())
    }
}
