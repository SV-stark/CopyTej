pub mod commands;
pub mod engine;
pub mod errors;
pub mod interceptor;
pub mod ipc;
pub mod store;
pub mod ui;

use crate::engine::TransferEngine;
use crate::engine::conflict::ConflictManager;
use crate::engine::queue::QueueManager;
use crate::store::db::DbManager;
use gpui_kit::*;
use std::sync::Arc;

struct CliArgs {
    src_paths: Vec<String>,
    dest_dir: Option<String>,
    is_move: bool,
}

fn parse_cli_args() -> Option<CliArgs> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() <= 1 {
        return None;
    }

    let mut src_paths = Vec::new();
    let mut dest_dir = None;
    let mut is_move = false;
    let mut i = 1;

    while i < args.len() {
        match args[i].as_str() {
            "-d" | "--dest" => {
                if i + 1 < args.len() {
                    dest_dir = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-m" | "--move" => {
                is_move = true;
                i += 1;
            }
            "-c" | "--copy" => {
                is_move = false;
                i += 1;
            }
            s => {
                if !s.starts_with('-') {
                    src_paths.push(s.to_string());
                }
                i += 1;
            }
        }
    }

    if src_paths.is_empty() {
        None
    } else {
        Some(CliArgs {
            src_paths,
            dest_dir,
            is_move,
        })
    }
}

pub fn run() {
    let _ = tracing_subscriber::fmt::try_init();
    tracing::info!("Starting CopyTej Pure Rust Application with GPUI...");

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Failed to initialize Tokio runtime: {}", e);
            return;
        }
    };
    let rt_handle = rt.handle().clone();

    let cli_args = parse_cli_args();

    #[cfg(windows)]
    if let Some(ref args) = cli_args {
        let spec = ipc::pipe_server::PipeJobSpec {
            src_paths: args.src_paths.clone(),
            dest_dir: args.dest_dir.clone().unwrap_or_default(),
            is_move: args.is_move,
        };

        if rt.block_on(ipc::pipe_server::try_send_to_pipe(spec)) {
            // Forwarded successfully to the running instance, exit immediately
            return;
        }
    }

    // Determine database path in app data directory
    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("CopyTej");
    let _ = std::fs::create_dir_all(&data_dir);
    let db_path = data_dir.join("copytej.db");

    let db = match DbManager::new(db_path) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            eprintln!("Failed to initialize database: {}", e);
            return;
        }
    };
    let _ = db.reset_running_jobs();

    let engine = Arc::new(TransferEngine::new());
    if let Ok(Some(limit_str)) = db.get_setting("speed_limit_kbps") {
        let limit = limit_str.parse::<u64>().unwrap_or(0);
        engine
            .global_speed_limit_kbps
            .store(limit, std::sync::atomic::Ordering::SeqCst);
    }

    let conflict_manager = Arc::new(ConflictManager::new());
    let queue_manager = Arc::new(QueueManager::new(
        Arc::clone(&db),
        Arc::clone(&engine),
        Arc::clone(&conflict_manager),
        rt_handle.clone(),
    ));

    // Start background transfer worker
    Arc::clone(&queue_manager).start_worker();

    // Start Named Pipe server on Windows for single-instance IPC
    #[cfg(windows)]
    {
        crate::ipc::pipe_server::start_pipe_server(Arc::clone(&queue_manager), rt_handle.clone());
    }

    // Start Windows Explorer Interceptor (Ctrl+Shift+V hotkey + optional Ctrl+V hook)
    #[cfg(windows)]
    {
        let ctrl_v_enabled = db
            .get_setting("intercept_ctrl_v")
            .unwrap_or_default()
            .map(|v| v == "true")
            .unwrap_or(false);
        crate::interceptor::set_ctrl_v_intercept_enabled(ctrl_v_enabled);
        crate::interceptor::start_interceptor(Arc::clone(&queue_manager), rt_handle.clone());
    }

    let mut initial_src = cli_args
        .as_ref()
        .map(|a| a.src_paths.clone())
        .unwrap_or_default();
    let initial_is_move = cli_args.as_ref().map(|a| a.is_move).unwrap_or(false);

    if let Some(ref args) = cli_args
        && let Some(ref dest) = args.dest_dir
        && !dest.trim().is_empty()
        && !args.src_paths.is_empty()
    {
        let qm = Arc::clone(&queue_manager);
        let srcs = args.src_paths.clone();
        let dest_dir = dest.clone();
        let is_move = args.is_move;
        rt_handle.spawn(async move {
            if let Err(e) = qm.add_job(srcs, dest_dir, is_move).await {
                tracing::error!("Failed to queue CLI transfer job: {}", e);
            }
        });
        initial_src.clear();
    }

    // Launch GPUI Kit application (keep `rt` alive for the entire process lifetime)
    let _rt_guard = rt;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::register_keybindings(cx);

            let window_bounds = Bounds::centered(None, size(px(980.0), px(700.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(window_bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("CopyTej — High-Speed File Transfer".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            let db_view = Arc::clone(&db);
            let engine_view = Arc::clone(&engine);
            let queue_manager_view = Arc::clone(&queue_manager);
            let conflict_manager_view = Arc::clone(&conflict_manager);
            let ui_rt_handle = rt_handle.clone();

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    ui::CopyTejApp::new(
                        db_view,
                        engine_view,
                        queue_manager_view,
                        conflict_manager_view,
                        ui_rt_handle,
                        initial_src,
                        initial_is_move,
                        window,
                        cx,
                    )
                })
            })
            .detach_and_log_err(cx);
        });
}
