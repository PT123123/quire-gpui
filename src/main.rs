// 桌面端始终走 Windows GUI 子系统：debug 和 release 都不附带控制台窗口。
#![windows_subsystem = "windows"]

mod icons;
mod input;
mod mcp;
mod mcp_tools;
mod platform;
mod sync_client;
mod view;

use anyhow::{Context, Result, bail};
use gpui::{prelude::*, *};
use quire_core::core::command::Command;
use quire_core::core::types::BlockId;
use quire_gpui::session::Session;
use std::path::PathBuf;

/// A panic raised inside a Windows message callback cannot unwind out of the
/// `extern "system"` window procedure: Rust prints the message and the OS ends
/// the process with 0xC0000409. In a GUI-subsystem release build even the
/// printed message is lost, which is exactly what the two 0.1.27/0.1.28 WER
/// reports showed — only `ucrtbase.dll` + `c0000409`, no cause. Keep the
/// default hook, and mirror every panic to a small rotating text file so the
/// next crash names the line instead of leaving another anonymous bucket.
fn panic_log_path() -> PathBuf {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("QuireGPUI");
    dir.join("panic-report.txt")
}

fn install_panic_logger() {
    install_panic_logger_at(panic_log_path());
}

fn install_panic_logger_at(path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let path = path.clone();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let stamp = chrono_like_utc_now();
        let backtrace = std::backtrace::Backtrace::force_capture();
        let mut report = format!(
            "\n--- {stamp} ---\npanic: {}\nat: {}\n{backtrace}\n",
            info.payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<non-string payload>"),
            info.location().map_or("<no location>".to_owned(), |loc| {
                format!("{}:{}:{}", loc.file(), loc.line(), loc.column())
            }),
        );
        // Keep the file bounded: a process can panic more than once before it
        // dies, and a crash report is useful only if the newest one survives.
        if let Ok(old) = std::fs::read_to_string(&path) {
            let tail = old.lines().rev().take(120).collect::<Vec<_>>();
            let dropped = old.lines().count().saturating_sub(tail.len());
            if dropped > 0 {
                report.push_str(&format!("<trimmed {dropped} earlier lines>\n"));
            }
            report.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            report.push('\n');
        }
        let _ = std::fs::write(&path, report);
    }));
}

/// `chrono` is not a dependency here; a Unix second is enough to order crashes
/// and needs no new crate (nor a locale-dependent format).
fn chrono_like_utc_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("unix {secs}")
}

fn main() {
    install_panic_logger();
    if let Err(error) = run() {
        eprintln!("Quire GPUI: {error:#}");
        std::process::exit(1);
    }
}

/// Where both Quire desktops keep their library: `%APPDATA%\Quire\quire.db`.
///
/// That is the legacy app's own default, so pointing GPUI at it takes no flag,
/// no shortcut edit and no rebuild of the old version. Before 2026-11-06 GPUI
/// defaulted to `%LOCALAPPDATA%\QuireGPUI\`, i.e. a second library; the user
/// decision on that date was that the two UIs share one data backend.
/// `--db` still overrides this, and every test, benchmark and smoke run names
/// its own file, so nothing but a real launch lands here by accident.
fn shared_library_path(appdata: Option<std::ffi::OsString>) -> PathBuf {
    appdata
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Quire")
        .join("quire.db")
}

fn run() -> Result<()> {
    let mut path = None;
    let mut theme: Option<String> = None;
    let mut theme_overridden = false;
    let mut dump = false;
    let mut smoke = false;
    let mut smoke_recovery = false;
    let mut smoke_blocks = 0usize;
    let mut stdio = false;
    let mut start_hidden = false;
    let mut share_port = None;
    let mut pull_url = None;
    let mut import_library = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => path = Some(PathBuf::from(args.next().context("--db 需要路径")?)),
            "--import-library" => {
                import_library = Some(PathBuf::from(
                    args.next().context("--import-library 需要路径")?,
                ))
            }
            "--theme" => {
                theme_overridden = true;
                theme = Some(args.next().context("--theme 需要 ID")?);
            }
            "--dump-state" => dump = true,
            "--smoke-test" => smoke = true,
            "--smoke-recovery" => smoke_recovery = true,
            "--smoke-blocks" => {
                smoke_blocks = args
                    .next()
                    .context("--smoke-blocks 需要数量")?
                    .parse()
                    .context("--smoke-blocks 需要正整数")?;
            }
            "--share" => share_port = Some(quire_core::services::lan_server::DEFAULT_PORT),
            "--share-port" => {
                let port = args
                    .next()
                    .context("--share-port 需要端口")?
                    .parse::<u16>()
                    .context("--share-port 需要 1–65535 端口")?;
                if port == 0 {
                    bail!("--share-port 需要 1–65535 端口");
                }
                share_port = Some(port);
            }
            "--pull" => pull_url = Some(args.next().context("--pull 需要 URL")?),
            "--stdio" | "mcp" => stdio = true,
            "--autostart" => start_hidden = true,
            "--help" | "-h" => {
                println!(
                    "quire-gpui [--db PATH] [--theme ID] [--dump-state] [--share] [--share-port PORT] [--pull URL] [--autostart]\nquire-gpui --import-library PATH: merge that SQLite library into the one this run opens, print what changed, and exit without a window.\nquire-gpui --stdio [--db PATH]: bridge MCP stdio to the running Quire HTTP service. The database path locates its adjacent mcp.json pointer.\n--autostart: launch hidden in the tray, as the login-startup entry does.\n--share: serve this workspace read-only on the LAN at port 5877.\n--share-port PORT: serve read-only on the LAN at the specified port.\n--pull URL: import pages from a Quire LAN share endpoint.\n--smoke-test: requires a NEW --db path and refuses an existing adjacent mcp.json; exercises isolated UI/MCP paths, NOT real OS IME.\n--smoke-recovery: with --smoke-test only, requires an existing isolated database that recovers from a backup.\n--smoke-blocks N: with --smoke-test, add N synthetic paragraph blocks (max 10000) to the isolated test page."
                );
                return Ok(());
            }
            _ if arg.starts_with("--theme=") => {
                theme_overridden = true;
                theme = Some(arg[8..].to_owned());
            }
            _ if arg.starts_with("--db=") => path = Some(PathBuf::from(&arg[5..])),
            _ => bail!("未知参数：{arg}"),
        }
    }
    if smoke_recovery && !smoke {
        bail!("--smoke-recovery 只能与 --smoke-test 同用");
    }
    if smoke
        && (path.is_none()
            || path
                .as_ref()
                .is_some_and(|path| path.exists() != smoke_recovery))
    {
        bail!(
            "--smoke-test 只允许显式隔离 --db；恢复模式须指定已存在的测试库，其余 smoke 须指定新路径"
        );
    }
    if smoke_blocks > 10_000 {
        bail!("--smoke-blocks 最多支持 10000 块");
    }
    if smoke_blocks > 0 && !smoke {
        bail!("--smoke-blocks 只能与 --smoke-test 同用");
    }
    if smoke && (share_port.is_some() || pull_url.is_some()) {
        bail!("--smoke-test 不允许启动局域网分享或拉取外部页面");
    }
    if dump && path.as_ref().is_none_or(|p| !p.exists()) {
        bail!("--dump-state 需要已存在的 --db 库");
    }
    if let Some(source) = import_library.as_deref() {
        if smoke || smoke_blocks > 0 || stdio || dump {
            bail!(
                "--import-library 是独立的一次性合并命令，不与 --smoke-test/--smoke-blocks/--stdio/--dump-state 同用"
            );
        }
        if !source.is_file() {
            bail!(
                "--import-library 需要一个已存在的 SQLite 库：{}",
                source.display()
            );
        }
    }
    let path = path.unwrap_or_else(|| shared_library_path(std::env::var_os("APPDATA")));
    let path = std::path::absolute(path)?;
    if smoke
        && path
            .parent()
            .is_some_and(|parent| crate::mcp::pointer_path(parent).exists())
    {
        bail!("--smoke-test 拒绝覆盖数据库目录中已有的 MCP mcp.json 指针");
    }
    if stdio {
        return mcp::run_stdio_bridge(&path).map_err(anyhow::Error::msg);
    }
    eprintln!("Quire GPUI database: {}", path.display());
    if dump {
        use quire_core::core::persistence::Repository;
        let repo = quire_core::storage::SqliteRepository::open(&path)?;
        let state = repo.load()?;
        let organizer = repo.load_organizer()?;
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "pages": state.pages.iter().map(|p| serde_json::json!({"id":p.id.0,"title":p.title})).collect::<Vec<_>>(),
                "blocks": state.blocks.iter().map(|b| serde_json::json!({"id":b.id.0,"page":b.page.0,"kind":b.kind.as_str(),"text":b.text})).collect::<Vec<_>>(),
                "notes": organizer.live_notes().map(|note| serde_json::json!({"id":note.id.0,"title":note.title,"body":note.body,"tags":note.tags})).collect::<Vec<_>>()
            }))?
        );
        return Ok(());
    }
    // Keep the login-startup entry pointing at the executable that is actually
    // running: workshop deploys change the versioned file name every release.
    // Smoke runs are isolated and must not touch the real registry.
    if !smoke && let Err(error) = platform::register_start_at_login() {
        eprintln!("Quire GPUI: 开机自启注册失败：{error}");
    }
    // Single instance per database: a newer build asks the running one to save
    // and quit so the new version takes over; an equal or older build merely
    // shows the existing window and exits quietly. A --import-library run must
    // not do either — the merge has to report what it did, or fail loudly,
    // rather than exit 0 while a window nobody asked for keeps the library open.
    if import_library.is_none() && !smoke {
        let version = env!("CARGO_PKG_VERSION");
        if platform::replace_running_instance(&path, version) {
            eprintln!("Quire GPUI {version} took over from the previous instance");
        } else if platform::activate_running_instance(&path) {
            eprintln!("Quire GPUI already runs for this database; asked it to show its window");
            return Ok(());
        }
    }
    let mut session = match Session::open(&path) {
        Ok(session) => session,
        Err(error) => {
            if import_library.is_none() {
                crate::platform::show_startup_error(&format!(
                    "无法打开 Quire 数据库：\n{}\n\n程序不会覆盖或重建该文件。请检查文件权限、磁盘状态，或从备份恢复。",
                    error
                ));
            }
            return Err(error);
        }
    };
    if let Some(source) = import_library.as_deref() {
        let report = session.import_library(source)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "source": source.display().to_string(),
                "target": path.display().to_string(),
                "pages": { "before": report.pages_before, "after": report.pages_after },
                "blocks": { "before": report.blocks_before, "after": report.blocks_after },
                "notes": { "before": report.notes_before, "after": report.notes_after },
                "tasks": { "before": report.tasks_before, "after": report.tasks_after },
                "attachments": { "before": report.attachments_before, "after": report.attachments_after },
                "imported_pages": report.imported_pages,
            }))?
        );
        return Ok(());
    }
    if smoke_recovery && session.startup_notice.is_none() {
        bail!("--smoke-recovery 数据库没有触发备份恢复");
    }
    let mut lan_share_notice = None;
    if let Some(url) = pull_url.as_deref() {
        match pull_lan_pages(&mut session, url) {
            Ok(count) => eprintln!("Imported {count} pages from LAN share {url}"),
            Err(error) => {
                let message = format!("局域网导入失败：{error}");
                eprintln!("Quire GPUI: {message}");
                lan_share_notice = Some(message);
            }
        }
    }
    let configured_share_port = share_port.or_else(|| {
        (session.setting("lan.share") == Some("1"))
            .then_some(quire_core::services::lan_server::DEFAULT_PORT)
    });
    let mut lan_share_active = false;
    if let Some(port) = configured_share_port {
        let server = quire_core::services::lan_server::LanServer::new(session.repo.clone(), port);
        match server.bind() {
            Ok(listener) => {
                let local_addr = listener.local_addr().ok();
                match std::thread::Builder::new()
                    .name("quire-lan-share".into())
                    .spawn(move || server.serve(listener))
                {
                    Ok(_) => {
                        lan_share_active = true;
                        eprintln!("Quire GPUI read-only LAN share listening on {local_addr:?}");
                    }
                    Err(error) => {
                        let message = format!("局域网共享启动失败：{error}");
                        eprintln!("Quire GPUI: {message}");
                        lan_share_notice = Some(message);
                    }
                }
            }
            Err(error) => {
                let message = format!("局域网只读共享无法监听端口 {port}：{error}");
                eprintln!("Quire GPUI: {message}");
                lan_share_notice = Some(message);
            }
        }
    }
    if smoke_recovery {
        eprintln!("SMOKE: isolated database recovery warning was received");
    }
    if smoke {
        // Exercise the persisted startup preference in the same isolated
        // database as the rest of the window smoke. This also makes the later
        // platform quick-note event verify that repeated activation reuses the
        // startup-created popup instead of opening a second draft.
        session.set_setting("gpui.quick-note-on-start", "true");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let mcp_port = listener.local_addr()?.port();
        drop(listener);
        session.set_setting("gpui.mcp.port", mcp_port.to_string());
        session.set_setting("gpui.mcp.token", "quire-gpui-isolated-smoke-token");
        session.persistence.force_flush()?;
    }
    let mut smoke_board_block = None;
    if smoke && !smoke_recovery {
        let database_command = Command::AppendBlock {
            kind: quire_core::core::types::BlockKind::Database,
            text: String::new(),
        };
        session.execute(database_command);
        let board_block = session
            .blocks()
            .last()
            .context("cannot create isolated board smoke block")?
            .id;
        smoke_board_block = Some(board_block);
        let database = session
            .make_database(board_block, "看板渲染回归".into())
            .context("cannot seed isolated board database")?;
        let title_property = session
            .databases
            .title_property(database)
            .context("board smoke database is missing its title property")?
            .id;
        let checkbox_property = session
            .add_database_property(
                board_block,
                "完成".into(),
                quire_core::core::database::PropertyKind::Checkbox,
            )
            .context("cannot add the board smoke group property")?;
        let date_property = session
            .add_database_property(
                board_block,
                "日期".into(),
                quire_core::core::database::PropertyKind::Date,
            )
            .context("cannot add the calendar smoke property")?;
        let end_date_property = session
            .add_database_property(
                board_block,
                "结束日期".into(),
                quire_core::core::database::PropertyKind::Date,
            )
            .context("cannot add the timeline smoke end date")?;
        let view = session
            .databases
            .views_of(database)
            .next()
            .context("board smoke database is missing its view")?
            .id;
        let mut definition = quire_core::core::database_view::ViewDefinition::new();
        definition.set_group(Some(checkbox_property));
        definition.set_date(Some(date_property));
        definition.set_end(Some(end_date_property));
        session.set_database_view_definition(board_block, view, definition.to_text())?;
        session.set_database_view_layout(
            board_block,
            view,
            quire_core::core::database::ViewLayout::Board,
        )?;
        for (title, checked, start, end) in [
            ("未完成示例", "false", "2026-10-15T14:30", "2026-11-04"),
            ("已完成示例", "true", "2026-10-15T14:30", "2026-11-04"),
            ("跨月任务", "false", "2026-09-28", "2026-10-05"),
        ] {
            let record = session
                .add_database_record(board_block)
                .context("cannot add a board smoke record")?;
            session.set_database_cell(board_block, record, title_property, title)?;
            session.set_database_cell(board_block, record, checkbox_property, checked)?;
            session.set_database_cell(board_block, record, date_property, start)?;
            session.set_database_cell(board_block, record, end_date_property, end)?;
        }
        session.persistence.force_flush()?;
        eprintln!("Seeded a grouped, two-column board in the isolated smoke database");
    }
    if smoke_blocks > 0 {
        let anchor = smoke_board_block
            .or_else(|| session.blocks().first().map(|block| block.id))
            .context("测试页没有可用的插入位置")?;
        let template = session
            .blocks()
            .iter()
            .find(|block| block.kind == quire_core::core::types::BlockKind::Paragraph)
            .context("测试页没有可用的段落模板")?
            .clone();
        let mut template = template;
        template.parent = None;
        template.marks.clear();
        let blocks = (0..smoke_blocks)
            .map(|index| {
                let mut block = template.clone();
                block.id = BlockId(u64::MAX - index as u64);
                block.text = format!("Synthetic virtualized paragraph {}", index + 1);
                block
            })
            .collect();
        session.execute(Command::InsertForest {
            anchor: Some(anchor),
            blocks,
        });
        eprintln!("Seeded {smoke_blocks} synthetic blocks in the isolated test database");
    } else if smoke_board_block.is_some() {
        session.execute(Command::AppendBlock {
            kind: quire_core::core::types::BlockKind::Paragraph,
            text: "隔离看板 smoke 锚点".into(),
        });
    }
    let sync_listener_warning = sync_listener_preflight(quire_core::services::sync::SYNC_PORT);
    let theme = theme
        .or_else(|| session.setting("gpui.theme").map(str::to_owned))
        .unwrap_or_else(|| "midnight".into());
    platform::set_theme(&theme);
    platform::set_application_id();
    let (shell_tx, shell_rx) = std::sync::mpsc::channel();
    {
        let handoff_tx = shell_tx.clone();
        let handoff_path = path.clone();
        let quit_tx = handoff_tx.clone();
        platform::listen_for_secondary_launches(
            &handoff_path,
            move || {
                let _ = handoff_tx.send(platform::ShellEvent::ShowMain);
            },
            move || {
                let _ = quit_tx.send(platform::ShellEvent::Quit);
            },
        );
    }
    let platform_services = platform::install(shell_tx);
    let tray_available = platform_services.tray_available;
    let app = Application::new().with_assets(icons::QuireAssets);
    app.run(move |cx: &mut App| {
        input::bind_keys(cx);
        view::bind_keys(cx);
        // The Slint reference's window is 1280×800. GPUI's custom frame paints
        // through the invisible resize edge, so the client surface uses that
        // same full window footprint.
        let bounds = restored_window_bounds(&session, cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(quire_gpui::APP_LABEL.into()),
                    // The reference uses its own 40px titlebar and window
                    // controls. GPUI's transparent titlebar enables the same
                    // client-side titlebar on Windows while preserving resize.
                    appears_transparent: true,
                    ..Default::default()
                }),
                // The narrowest supported shell: at 720px the medium layout
                // still has the 72pt icon rail plus a readable document
                // column; 520 keeps the top bar and a few lines of copy.
                window_min_size: Some(size(px(720.), px(520.))),
                // A login launch (`--autostart`) stays in the tray. If the tray
                // could not be installed, hiding would strand the process, so
                // the window is shown instead.
                show: !start_hidden || !tray_available,
                focus: !start_hidden,
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    view::Workspace::new(
                        session,
                        &theme,
                        theme_overridden,
                        smoke,
                        tray_available,
                        sync_listener_warning.clone(),
                        lan_share_active,
                        lan_share_notice.clone(),
                        shell_rx,
                        platform_services,
                        window,
                        cx,
                    )
                })
            },
        );
        match window {
            Ok(window) => {
                let weak = window
                    .update(cx, |view, window, cx| {
                        if start_hidden && tray_available {
                            crate::platform::set_main_window_visible(window, false);
                        } else {
                            view.focus_first(window, cx);
                            cx.activate(true);
                        }
                        cx.entity().downgrade()
                    })
                    .expect("initial window update");
                window
                    .update(cx, |_, window, cx| {
                        // GPUI never tells Windows what the window looks like,
                        // so the taskbar button would carry the generic
                        // placeholder picture instead of the Quire mark.
                        crate::platform::set_window_icon(window);
                        // DWM rounds and shadows windowed frames; maximized
                        // windows stay square. This also covers the custom
                        // transparent titlebar, which is client area.
                        crate::platform::sync_window_frame(window);
                        // Saving first and hiding to the tray rather than
                        // quitting live in one place: the title bar's own
                        // close button takes this same route.
                        window.on_window_should_close(cx, move |window, cx| {
                            if let Some(view) = weak.upgrade() {
                                view.update(cx, |view, cx| view.system_close(window, cx));
                                false
                            } else {
                                true
                            }
                        });
                    })
                    .expect("close handler");
            }
            Err(error) => {
                eprintln!("无法创建窗口：{error:#}");
                cx.quit();
            }
        }
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
    Ok(())
}

fn pull_lan_pages(session: &mut Session, url: &str) -> Result<usize> {
    let pages =
        quire_core::services::lan_client::pull_workspace(url).map_err(anyhow::Error::msg)?;
    let count = pages.len();
    let selected_page = session.page.id;
    for (title, markdown) in pages {
        let safe_title = if title.trim().is_empty() {
            "已导入".to_owned()
        } else {
            title.trim().to_owned()
        };
        session.import_markdown(safe_title, &markdown);
    }
    if count > 0 {
        // LAN import creates sibling pages but must not navigate away from the
        // page the user was reading when the pull began (same as the Slint UI).
        let _ = session.select_page(selected_page);
        session.persistence.force_flush()?;
    }
    Ok(count)
}

fn restored_window_bounds(session: &Session, cx: &App) -> Bounds<Pixels> {
    let fallback = || Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let Some(bounds) = session
        .setting("window.x")
        .zip(session.setting("window.y"))
        .zip(session.setting("window.w"))
        .zip(session.setting("window.h"))
        .and_then(|(((x, y), width), height)| parse_window_bounds(x, y, width, height))
    else {
        return fallback();
    };
    let visible = cx.displays().into_iter().any(|display| {
        let intersection = bounds.intersect(&display.bounds());
        f32::from(intersection.size.width) >= 160. && f32::from(intersection.size.height) >= 40.
    });
    if visible { bounds } else { fallback() }
}

fn sync_listener_preflight(port: u16) -> Option<String> {
    std::net::TcpListener::bind(("0.0.0.0", port))
        .err()
        .map(|error| {
            format!(
                "同步监听端口 {port} 启动时已被占用：{}。本机可能无法接收其他设备发起的同步，请关闭占用程序后重启 Quire。",
                error
            )
        })
}

fn parse_window_bounds(x: &str, y: &str, width: &str, height: &str) -> Option<Bounds<Pixels>> {
    let (x, y, width, height) = (
        x.parse::<f32>().ok()?,
        y.parse::<f32>().ok()?,
        width.parse::<f32>().ok()?,
        height.parse::<f32>().ok()?,
    );
    if ![x, y, width, height].into_iter().all(f32::is_finite)
        || width < 924.
        || height < 591.
        || width > 16_384.
        || height > 16_384.
    {
        return None;
    }
    Some(Bounds::new(
        point(px(x), px(y)),
        size(px(width), px(height)),
    ))
}

#[cfg(test)]
mod window_geometry_tests {
    use super::{
        parse_window_bounds, pull_lan_pages, shared_library_path, sync_listener_preflight,
    };

    /// Both desktops read and write one library, at the path the legacy app
    /// already uses by default — no flag, no shortcut edit, no rebuild of it.
    #[test]
    fn the_default_library_is_the_one_the_legacy_desktop_already_uses() {
        let path = shared_library_path(Some(std::ffi::OsString::from("R:/Roaming")));
        assert_eq!(
            path,
            std::path::PathBuf::from("R:/Roaming")
                .join("Quire")
                .join("quire.db")
        );
        assert!(
            !path.to_string_lossy().contains("QuireGPUI"),
            "the old per-UI library must not be the default any more: {path:?}"
        );
        // No roaming profile (a service account, a stripped runner): a temp
        // folder, never a guess at somebody's real library.
        let fallback = shared_library_path(None);
        assert_eq!(fallback.file_name().unwrap(), "quire.db");
        assert_eq!(fallback.parent().unwrap().file_name().unwrap(), "Quire");
    }

    #[test]
    fn handoff_pipe_names_are_stable_and_per_database() {
        use crate::platform::handoff_pipe_name;
        let first = std::path::Path::new("C:\\workspaces\\a\\quire.db");
        let second = std::path::Path::new("C:\\workspaces\\b\\quire.db");
        assert_eq!(handoff_pipe_name(first), handoff_pipe_name(first));
        assert_ne!(handoff_pipe_name(first), handoff_pipe_name(second));
        assert!(handoff_pipe_name(first).starts_with("\\\\.\\pipe\\quire-gpui-show-"));
    }

    #[cfg(windows)]
    #[test]
    fn secondary_launch_hands_off_through_the_named_pipe() {
        use crate::platform::{activate_running_instance, listen_for_secondary_launches};
        use std::time::Duration;

        let scratch = quire_core::testing::ScratchDir::new("gpui-single-instance");
        let path = scratch.path().join("quire.db");
        let (tx, rx) = std::sync::mpsc::channel();
        let quit_tx = tx.clone();
        listen_for_secondary_launches(
            &path,
            move || tx.send(()).expect("receiver alive"),
            move || {
                let _ = quit_tx.send(());
            },
        );
        // The server pipe appears asynchronously; retry until the handoff lands.
        let mut delivered = false;
        for _ in 0..50 {
            if activate_running_instance(&path) {
                delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            delivered,
            "the second launch must reach the running instance"
        );
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "the listener must signal ShowMain"
        );
        // A database nobody listens for is not a running instance.
        assert!(!activate_running_instance(&scratch.path().join("other.db")));
    }

    #[cfg(windows)]
    #[test]
    fn a_newer_build_asks_the_running_instance_to_quit() {
        use crate::platform::{activate_running_instance, listen_for_secondary_launches};
        use std::time::Duration;

        let scratch = quire_core::testing::ScratchDir::new("gpui-version-handoff");
        let path = scratch.path().join("quire.db");
        let (show_tx, show_rx) = std::sync::mpsc::channel();
        let (quit_tx, quit_rx) = std::sync::mpsc::channel();
        listen_for_secondary_launches(
            &path,
            move || {
                let _ = show_tx.send(());
            },
            move || {
                let _ = quit_tx.send(());
            },
        );
        // The server recreates its pipe after every message, so retry each
        // handoff until the listener instance is accepting clients again.
        let retry = |send: &dyn Fn() -> bool| {
            for _ in 0..50 {
                if send() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        // Older/equal build: only shows the existing window.
        assert!(retry(&|| crate::platform::write_handoff(
            &path,
            b"show replace:0.0.1"
        )));
        assert!(show_rx.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(quit_rx.try_recv().is_err());
        // Plain "show" from an old build still wakes the window.
        assert!(retry(&|| activate_running_instance(&path)));
        assert!(show_rx.recv_timeout(Duration::from_secs(2)).is_ok());
        // Newer build: the listener asks for graceful quit instead of showing.
        assert!(retry(&|| crate::platform::write_handoff(
            &path,
            b"show replace:99.0.0"
        )));
        assert!(quit_rx.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(show_rx.try_recv().is_err());
    }

    #[test]
    fn saved_window_bounds_accept_valid_position_and_size() {
        let bounds = parse_window_bounds("120", "80", "1440", "900").unwrap();
        assert_eq!(f32::from(bounds.origin.x), 120.);
        assert_eq!(f32::from(bounds.origin.y), 80.);
        assert_eq!(f32::from(bounds.size.width), 1440.);
        assert_eq!(f32::from(bounds.size.height), 900.);
    }

    #[test]
    fn saved_window_bounds_reject_invalid_or_unusable_geometry() {
        for values in [
            ("NaN", "80", "1440", "900"),
            ("0", "0", "923", "900"),
            ("0", "0", "1440", "590"),
            ("0", "0", "20000", "900"),
            ("0", "0", "1440", "bad"),
        ] {
            assert!(parse_window_bounds(values.0, values.1, values.2, values.3).is_none());
        }
    }

    #[test]
    fn sync_listener_preflight_reports_an_occupied_port() {
        let listener = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let warning = sync_listener_preflight(port).unwrap();
        assert!(warning.contains(&port.to_string()));
        assert!(warning.contains("已被占用"));
    }

    #[test]
    fn sync_listener_preflight_accepts_a_free_port() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(sync_listener_preflight(port).is_none());
    }

    #[test]
    fn lan_pull_imports_from_the_read_only_core_share_server() {
        let source_scratch = quire_core::testing::ScratchDir::new("gpui-lan-share-source");
        let source_path = source_scratch.path().join("source.sqlite3");
        let mut source = quire_gpui::session::Session::open(&source_path).unwrap();
        source.import_markdown(
            "Shared sample".into(),
            "# Shared sample\n\nImported from the real LAN share server.",
        );
        source.persistence.force_flush().unwrap();
        let server = quire_core::services::lan_server::LanServer::new(source.repo.clone(), 0);
        let listener = server.bind().unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || server.serve(listener));

        let destination_scratch = quire_core::testing::ScratchDir::new("gpui-lan-pull-destination");
        let destination_path = destination_scratch.path().join("destination.sqlite3");
        let mut session = quire_gpui::session::Session::open(&destination_path).unwrap();
        let selected_before = session.page.id;

        let count = pull_lan_pages(&mut session, &format!("http://127.0.0.1:{port}"))
            .expect("pull should import through the actual read-only LAN server");
        assert!(count >= 1);
        assert_eq!(session.page.id, selected_before);
        assert!(
            session
                .pages
                .iter()
                .any(|page| page.title == "Shared sample")
        );
        let imported = session
            .pages
            .iter()
            .find(|page| page.title == "Shared sample")
            .unwrap();
        assert!(
            session
                .document
                .page_blocks(imported.id)
                .iter()
                .any(|block| block
                    .text
                    .contains("Imported from the real LAN share server."))
        );

        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"POST /api/export HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.0 405"),
            "share endpoint must reject writes: {response}"
        );
    }
}

#[cfg(test)]
mod panic_logger_tests {
    use super::{chrono_like_utc_now, install_panic_logger_at};

    #[test]
    fn a_panic_is_written_before_the_process_dies() {
        let scratch = quire_core::testing::ScratchDir::new("gpui-panic-report");
        let report = scratch.path().join("panic-report.txt");
        let previous = std::panic::take_hook();
        install_panic_logger_at(report.clone());
        let result = std::panic::catch_unwind(|| panic!("崩溃日志标记 gpui-0x1"));
        std::panic::set_hook(previous);
        assert!(result.is_err());

        let text = std::fs::read_to_string(&report).expect("the hook must write a report");
        assert!(
            text.contains("崩溃日志标记 gpui-0x1"),
            "the panic payload is the whole point of the file: {text}"
        );
        assert!(
            text.contains("at: src/main.rs") || text.contains("at: src\\main.rs"),
            "location must survive: {text}"
        );
        assert!(text.contains("unix "), "timestamp must survive: {text}");
        assert!(
            chrono_like_utc_now().starts_with("unix "),
            "the stamp helper has no calendar dependency"
        );
    }
}
