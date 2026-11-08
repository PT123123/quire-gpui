use quire_core::core::command::Command;
use quire_core::core::organizer::{NoteId, TaskId};
use quire_core::core::types::AttachmentId;
use quire_core::services::sync::{
    engine::{DeviceInfo, Job, PeerRecord},
    model::SyncSnapshot,
    server::SyncServer,
    transport,
};
use quire_gpui::session::Session;
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// The row number this device holds for the note the peer minted under `uuid`.
///
/// SPEC §四十一: an organizer row's integer id is 每台设备自己的行号, and a row
/// that only the peer has is inserted here under a fresh local id — the uuid is
/// the name that travels, the id is not. So a cross-device assertion looks the
/// row up by uuid and then uses the id *of the device it is asserting about*.
fn note_id_by_uuid(session: &Session, uuid: &str) -> Option<NoteId> {
    session
        .organizer
        .notes
        .iter()
        .find(|note| note.uuid == uuid)
        .map(|note| note.id)
}

fn task_id_by_uuid(session: &Session, uuid: &str) -> Option<TaskId> {
    session
        .organizer
        .tasks
        .iter()
        .find(|task| task.uuid == uuid)
        .map(|task| task.id)
}

fn start_node(session: &mut Session) -> (u16, Receiver<Job>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind isolated sync endpoint");
    let port = listener.local_addr().unwrap().port();
    let mut info = session.sync_self_info();
    info.port = port;
    let (job_tx, job_rx) = mpsc::channel();
    let server = SyncServer::new(info, job_tx);
    std::thread::spawn(move || server.serve(listener));
    (port, job_rx)
}

fn answer_job(session: &mut Session, job: Job) {
    match job {
        Job::ExportSnapshot { reply } => {
            reply
                .send(session.sync_export().expect("export complete snapshot"))
                .unwrap();
        }
        Job::ApplyRemote {
            peer,
            snapshot,
            bytes,
            reply,
        } => {
            let result = session
                .sync_apply_remote(&snapshot, &bytes, &peer)
                .map_err(|error| error.to_string());
            reply.send(result).unwrap();
        }
        Job::ListLocalAttachments { reply } => {
            reply
                .send(session.attachments.keys().copied().collect())
                .unwrap();
        }
        Job::AttachmentBytes { id, reply } => {
            let bytes = session
                .attachment_path(AttachmentId(id))
                .and_then(|path| std::fs::read(path).ok())
                .unwrap_or_default();
            reply.send(bytes).unwrap();
        }
        Job::InboundPair { device, ip, reply } => {
            session.sync_note_device(
                &device.id,
                &device.name,
                &device.kind,
                &ip,
                device.port,
                Some(true),
            );
            reply.send(true).unwrap();
        }
        _ => panic!("unexpected sync job in loopback test"),
    }
}

fn request_while_pumping<T: Send + 'static>(
    jobs: &Receiver<Job>,
    session: &mut Session,
    request: impl FnOnce(Sender<Result<T, String>>) + Send + 'static,
) -> Result<T, String> {
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || request(done_tx));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match done_rx.try_recv() {
            Ok(result) => return result,
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err("loopback request worker ended without a response".into());
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        match jobs.recv_timeout(Duration::from_millis(10)) {
            Ok(job) => answer_job(session, job),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("sync server closed its job channel".into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= deadline {
            return Err("loopback sync endpoint timed out".into());
        }
    }
}

#[test]
fn two_isolated_sessions_exchange_changes_over_sync_http_and_reopen() -> anyhow::Result<()> {
    let scratch_a = quire_core::testing::ScratchDir::new("gpui-sync-node-a");
    let scratch_b = quire_core::testing::ScratchDir::new("gpui-sync-node-b");
    let path_a = scratch_a.path().join("node-a.db");
    let path_b = scratch_b.path().join("node-b.db");
    let mut a = Session::open(&path_a)?;
    let mut b = Session::open(&path_b)?;

    let note_a = a.create_note();
    a.update_note_editor(
        note_a,
        "来自 A 的笔记".into(),
        "经由同步 HTTP 往返".into(),
        vec!["loopback".into()],
    );
    let note_a_uuid = a.organizer.note(note_a).unwrap().uuid.clone();
    let page_b = b.create_page(None);
    b.set_page_title("来自 B 的页面".into());
    let database_block_b = b.blocks().first().unwrap().id;
    let database_b = b
        .make_database(database_block_b, "来自 B 的数据库".into())
        .unwrap();
    let record_b = b.add_database_record(database_block_b).unwrap();
    let property_b = b
        .add_database_property(
            database_block_b,
            "备注".into(),
            quire_core::core::database::PropertyKind::Text,
        )
        .unwrap();
    let files_property_b = b
        .add_database_property(
            database_block_b,
            "附件".into(),
            quire_core::core::database::PropertyKind::Files,
        )
        .unwrap();
    b.set_database_cell(database_block_b, record_b, property_b, "数据库单元同步")?;
    let database_attachment_fixture = scratch_b.path().join("database-attachment.bin");
    std::fs::write(
        &database_attachment_fixture,
        b"database loopback file\0\xff",
    )?;
    assert!(b.import_database_files(
        database_block_b,
        record_b,
        files_property_b,
        std::slice::from_ref(&database_attachment_fixture)
    )?);
    let database_attachment_id = match b.repo.cell(record_b, files_property_b)? {
        quire_core::core::database::CellValue::Items(ids) if ids.len() == 1 => {
            ids[0].parse::<u64>().expect("database attachment id")
        }
        value => panic!("unexpected database files cell: {value:?}"),
    };
    b.execute(Command::AppendBlock {
        kind: quire_core::core::types::BlockKind::Paragraph,
        text: "来自节点 B 的正文".into(),
    });
    let block_b = b
        .blocks()
        .iter()
        .find(|block| block.text == "来自节点 B 的正文")
        .unwrap()
        .id;
    let attachment_fixture = scratch_b.path().join("sync-attachment.txt");
    std::fs::write(&attachment_fixture, b"loopback attachment bytes")?;
    let attachment_block_b = b.import_attachment(block_b, &attachment_fixture, false)?;
    let attachment_b = b
        .blocks()
        .iter()
        .find(|block| block.id == attachment_block_b)
        .and_then(|block| block.attachment)
        .expect("imported file block references its attachment");

    let (port_a, _jobs_a) = start_node(&mut a);
    let (port_b, jobs_b) = start_node(&mut b);
    let (status, info_bytes) =
        transport::http_get("127.0.0.1", port_b, "/sync/info", Duration::from_secs(3))
            .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200);
    let info_b =
        DeviceInfo::from_json(&String::from_utf8(info_bytes)?).map_err(anyhow::Error::msg)?;
    assert_eq!(info_b.port, port_b);
    let peer_b = PeerRecord {
        id: info_b.id.clone(),
        name: info_b.name.clone(),
        kind: info_b.kind.clone(),
        ip: "127.0.0.1".into(),
        port: port_b,
        paired: true,
        last_seen: 0,
        last_sync: String::new(),
    };

    let jobs_b_snapshot = jobs_b;
    let (status, info_a_bytes) =
        transport::http_get("127.0.0.1", port_a, "/sync/info", Duration::from_secs(3))
            .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200);
    let info_a =
        DeviceInfo::from_json(&String::from_utf8(info_a_bytes)?).map_err(anyhow::Error::msg)?;
    let pair_body = info_a.to_json();
    let (status, body) = request_while_pumping(&jobs_b_snapshot, &mut b, move |reply| {
        let _ = reply.send(transport::http_post(
            "127.0.0.1",
            port_b,
            "/sync/pair",
            &pair_body,
            Duration::from_secs(3),
        ));
    })
    .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200, "{body}");
    assert!(
        b.sync_peers()
            .iter()
            .any(|peer| peer.id == info_a.id && peer.paired)
    );

    let (status, snapshot_bytes) = request_while_pumping(&jobs_b_snapshot, &mut b, move |reply| {
        let _ = reply.send(transport::http_get(
            "127.0.0.1",
            port_b,
            "/sync/snapshot",
            Duration::from_secs(3),
        ));
    })
    .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200);
    let remote_b =
        SyncSnapshot::from_json(&String::from_utf8(snapshot_bytes)?).map_err(anyhow::Error::msg)?;
    let mut attachment_bytes = Vec::new();
    for attachment in &remote_b.attachments {
        let attachment_id = attachment.id;
        let attachment_path = format!("/sync/attachment/{attachment_id}");
        let (status, bytes) = request_while_pumping(&jobs_b_snapshot, &mut b, move |reply| {
            let _ = reply.send(transport::http_get(
                "127.0.0.1",
                port_b,
                &attachment_path,
                Duration::from_secs(3),
            ));
        })
        .map_err(anyhow::Error::msg)?;
        assert_eq!(status, 200);
        attachment_bytes.push((attachment_id, bytes));
    }
    let merged_a = a.sync_apply_remote(&remote_b, &attachment_bytes, &peer_b)?;
    assert!(a.pages.iter().any(|page| page.id == page_b));
    assert!(
        a.databases
            .databases
            .iter()
            .any(|database| database.id == database_b)
    );
    assert_eq!(
        a.repo.cell(record_b, property_b)?,
        quire_core::core::database::CellValue::Text("数据库单元同步".into())
    );
    assert_eq!(
        std::fs::read(a.attachment_path(attachment_b).unwrap())?,
        b"loopback attachment bytes"
    );
    assert_eq!(
        a.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Items(vec![database_attachment_id.to_string()])
    );
    assert_eq!(
        std::fs::read(
            a.attachment_path(AttachmentId(database_attachment_id))
                .unwrap()
        )?,
        b"database loopback file\0\xff"
    );
    assert!(
        a.document
            .page_blocks(page_b)
            .iter()
            .any(|block| block.text == "来自节点 B 的正文")
    );

    let body = merged_a.to_json();
    let jobs_b_push = jobs_b_snapshot;
    let (status, response) = request_while_pumping(&jobs_b_push, &mut b, move |reply| {
        let _ = reply.send(transport::http_post(
            "127.0.0.1",
            port_b,
            "/sync/snapshot",
            &body,
            Duration::from_secs(3),
        ));
    })
    .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200, "{response}");
    let merged_b = SyncSnapshot::from_json(&response).map_err(anyhow::Error::msg)?;
    assert!(
        merged_b
            .notes
            .iter()
            .any(|note| note.title == "来自 A 的笔记")
    );
    let note_on_b = note_id_by_uuid(&b, &note_a_uuid).expect("A's note did not arrive on B");
    assert_eq!(
        b.organizer
            .notes
            .iter()
            .filter(|n| n.uuid == note_a_uuid)
            .count(),
        1,
        "one uuid is one row on B"
    );
    assert_eq!(b.organizer.note(note_on_b).unwrap().title, "来自 A 的笔记");
    assert!(b.pages.iter().any(|page| page.title == "来自 B 的页面"));
    assert!(
        b.databases
            .databases
            .iter()
            .any(|database| database.id == database_b)
    );
    assert_eq!(
        b.repo.cell(record_b, property_b)?,
        quire_core::core::database::CellValue::Text("数据库单元同步".into())
    );
    assert_eq!(
        b.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Items(vec![database_attachment_id.to_string()])
    );

    // Both sessions now share the same sync baseline. Make independent edits
    // on each side before the next exchange and require the merge response to
    // bring both nodes to the same organizer state.
    let peer_a = PeerRecord {
        id: info_a.id.clone(),
        name: info_a.name.clone(),
        kind: info_a.kind.clone(),
        ip: "127.0.0.1".into(),
        port: port_a,
        paired: true,
        last_seen: 0,
        last_sync: String::new(),
    };
    a.update_note_editor(
        note_a,
        "共享基线后的 A 笔记更新".into(),
        "A 在共同基线上更新了正文".into(),
        vec!["A-side".into()],
    );
    let task_b = b.create_task("共享基线后的 B 任务".into());
    assert!(b.update_task_editor(
        task_b,
        "共享基线后的 B 任务".into(),
        "B 在共同基线上新增了任务".into(),
        None,
    ));
    let task_b_uuid = b.organizer.task(task_b).unwrap().uuid.clone();
    let concurrent_b = b.sync_export()?;
    let merged_on_a = a.sync_apply_remote(&concurrent_b, &[], &peer_b)?;
    let note = a.organizer.note(note_a).expect("A note merged on A");
    assert_eq!(note.title, "共享基线后的 A 笔记更新");
    assert_eq!(note.body, "A 在共同基线上更新了正文");
    assert_eq!(note.tags, ["A-side"]);
    let task_on_a = task_id_by_uuid(&a, &task_b_uuid).expect("B's task did not arrive on A");
    let task = a.organizer.task(task_on_a).expect("B task merged on A");
    assert_eq!(task.title, "共享基线后的 B 任务");
    assert_eq!(task.notes, "B 在共同基线上新增了任务");
    b.sync_apply_remote(&merged_on_a, &[], &peer_a)?;
    let note = b.organizer.note(note_on_b).expect("A note merged on B");
    assert_eq!(note.title, "共享基线后的 A 笔记更新");
    assert_eq!(note.body, "A 在共同基线上更新了正文");
    assert_eq!(note.tags, ["A-side"]);
    let task = b.organizer.task(task_b).expect("B task retained on B");
    assert_eq!(task.title, "共享基线后的 B 任务");
    assert_eq!(task.notes, "B 在共同基线上新增了任务");

    // Same-field edits on a shared baseline must also converge through the
    // merge response, even though the winner is determined by core policy.
    a.update_note_editor(
        note_a,
        "共同基线冲突：节点 A".into(),
        "A 在共同基线上更新了正文".into(),
        vec!["A-side".into()],
    );
    b.update_note_editor(
        note_on_b,
        "共同基线冲突：节点 B".into(),
        "A 在共同基线上更新了正文".into(),
        vec!["A-side".into()],
    );
    let conflicting_b = b.sync_export()?;
    let merged_conflict_on_a = a.sync_apply_remote(&conflicting_b, &[], &peer_b)?;
    b.sync_apply_remote(&merged_conflict_on_a, &[], &peer_a)?;
    let resolved_note_title = a
        .organizer
        .note(note_a)
        .expect("conflicted note on A")
        .title
        .clone();
    assert!(matches!(
        resolved_note_title.as_str(),
        "共同基线冲突：节点 A" | "共同基线冲突：节点 B"
    ));
    assert_eq!(
        b.organizer
            .note(note_on_b)
            .expect("conflicted note on B")
            .title,
        resolved_note_title
    );

    // Database file removals travel as normal value tombstones. The attachment
    // bytes stay available for recovery; re-adding the reference after the
    // delete must make it visible in a later snapshot again.
    assert!(b.set_database_cell_many(database_block_b, record_b, files_property_b, &[])?);
    let deleted_snapshot = b.sync_export()?;
    assert!(
        deleted_snapshot
            .attachments
            .iter()
            .any(|attachment| attachment.id == attachment_b.0)
    );
    assert!(
        !deleted_snapshot
            .attachments
            .iter()
            .any(|attachment| attachment.id == database_attachment_id)
    );
    let deleted_on_a = a.sync_apply_remote(&deleted_snapshot, &[], &peer_b)?;
    assert_eq!(
        a.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Empty
    );
    b.sync_apply_remote(&deleted_on_a, &[], &peer_a)?;
    assert!(b.set_database_cell_many(
        database_block_b,
        record_b,
        files_property_b,
        &[database_attachment_id.to_string()]
    )?);
    let restored_snapshot = b.sync_export()?;
    assert!(
        restored_snapshot
            .attachments
            .iter()
            .any(|attachment| attachment.id == database_attachment_id)
    );
    a.sync_apply_remote(&restored_snapshot, &[], &peer_b)?;
    assert_eq!(
        a.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Items(vec![database_attachment_id.to_string()])
    );

    // The first server is also a real protocol endpoint; GET its info after
    // the exchange to prove the two nodes kept distinct, stable identities.
    let (status, info_a_bytes) =
        transport::http_get("127.0.0.1", port_a, "/sync/info", Duration::from_secs(3))
            .map_err(anyhow::Error::msg)?;
    assert_eq!(status, 200);
    let info_a =
        DeviceInfo::from_json(&String::from_utf8(info_a_bytes)?).map_err(anyhow::Error::msg)?;
    assert_ne!(info_a.id, info_b.id);
    a.persistence.force_flush()?;
    b.persistence.force_flush()?;
    drop(a);
    drop(b);

    let reopened_a = Session::open(&path_a)?;
    let reopened_b = Session::open(&path_b)?;
    assert!(reopened_a.organizer.note(note_a).is_some());
    assert_eq!(
        reopened_a.organizer.note(note_a).map(|note| (
            note.title.as_str(),
            note.body.as_str(),
            note.tags.as_slice()
        )),
        Some((
            resolved_note_title.as_str(),
            "A 在共同基线上更新了正文",
            &["A-side".to_string()][..]
        ))
    );
    assert!(
        reopened_a
            .pages
            .iter()
            .any(|page| page.title == "来自 B 的页面")
    );
    assert!(reopened_b.organizer.note(note_on_b).is_some());
    assert_eq!(
        reopened_b.organizer.note(note_on_b).map(|note| (
            note.title.as_str(),
            note.body.as_str(),
            note.tags.as_slice()
        )),
        Some((
            resolved_note_title.as_str(),
            "A 在共同基线上更新了正文",
            &["A-side".to_string()][..]
        ))
    );
    assert_eq!(
        reopened_b.organizer.note(note_on_b).unwrap().uuid,
        note_a_uuid
    );
    for (session, task) in [(&reopened_a, task_on_a), (&reopened_b, task_b)] {
        let task = session.organizer.task(task).expect("B task persisted");
        assert_eq!(task.title, "共享基线后的 B 任务");
        assert_eq!(task.notes, "B 在共同基线上新增了任务");
    }
    assert!(
        reopened_b
            .document
            .page_blocks(page_b)
            .iter()
            .any(|block| block.text == "来自节点 B 的正文")
    );
    assert!(
        reopened_a
            .databases
            .databases
            .iter()
            .any(|database| database.id == database_b)
    );
    assert_eq!(
        reopened_a.repo.cell(record_b, property_b)?,
        quire_core::core::database::CellValue::Text("数据库单元同步".into())
    );
    assert_eq!(
        std::fs::read(reopened_a.attachment_path(attachment_b).unwrap())?,
        b"loopback attachment bytes"
    );
    assert_eq!(
        reopened_a.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Items(vec![database_attachment_id.to_string()])
    );
    assert_eq!(
        std::fs::read(
            reopened_a
                .attachment_path(AttachmentId(database_attachment_id))
                .unwrap()
        )?,
        b"database loopback file\0\xff"
    );
    assert!(
        reopened_b
            .databases
            .databases
            .iter()
            .any(|database| database.id == database_b)
    );
    assert_eq!(
        reopened_b.repo.cell(record_b, property_b)?,
        quire_core::core::database::CellValue::Text("数据库单元同步".into())
    );
    assert_eq!(
        reopened_b.repo.cell(record_b, files_property_b)?,
        quire_core::core::database::CellValue::Items(vec![database_attachment_id.to_string()])
    );
    assert_eq!(
        std::fs::read(
            reopened_b
                .attachment_path(AttachmentId(database_attachment_id))
                .unwrap()
        )?,
        b"database loopback file\0\xff"
    );
    assert_eq!(
        std::fs::read(reopened_b.attachment_path(attachment_b).unwrap())?,
        b"loopback attachment bytes"
    );
    assert!(
        reopened_a
            .setting(&format!("sync.shadow.{}", info_b.id))
            .is_some()
    );
    assert!(
        reopened_b
            .setting(&format!("sync.shadow.{}", info_a.id))
            .is_some()
    );
    Ok(())
}
