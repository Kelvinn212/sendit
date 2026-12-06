#[cfg(target_os = "android")]
mod android_folder;
mod crypto;
mod discovery;
mod server;
mod state;
mod transfer;

use std::sync::Arc;

use serde::Serialize;
use state::AppState;
use tauri::Manager;
use uuid::Uuid;

struct Runtime {
    app: Arc<AppState>,
    port: u16,
}

#[derive(Serialize)]
struct Bootstrap {
    port: u16,
    key: String,
}

#[tauri::command]
fn bootstrap(runtime: tauri::State<'_, Runtime>) -> Bootstrap {
    Bootstrap {
        port: runtime.port,
        key: runtime.app.admin_key.clone(),
    }
}

#[tauri::command]
async fn open_received(
    app: tauri::AppHandle,
    runtime: tauri::State<'_, Runtime>,
    id: String,
    reveal: bool,
) -> Result<(), String> {
    let id = Uuid::parse_str(&id).map_err(|_| "Unknown transfer".to_string())?;
    let entry = runtime.app.entries.read().await.get(&id).cloned();
    let live_path = if let Some(entry) = entry.filter(|entry| !entry.is_sender()) {
        entry.path().await
    } else {
        None
    };
    let path = match live_path {
        Some(path) => path,
        None => runtime
            .app
            .history
            .lock()
            .await
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| item.path.clone())
            .ok_or_else(|| "This file is no longer in the receive folder".to_string())?,
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_opener::OpenerExt;
        if reveal {
            app.opener()
                .reveal_item_in_dir(&path)
                .map_err(|error| error.to_string())
        } else {
            app.opener()
                .open_path(path.to_string_lossy(), None::<&str>)
                .map_err(|error| error.to_string())
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        if reveal {
            return Err("Reveal in folder is available on desktop".into());
        }
        if !tokio::fs::metadata(&path)
            .await
            .is_ok_and(|metadata| metadata.is_file())
        {
            return Err("This file is no longer in the receive folder".into());
        }
        tauri_plugin_sendit_mobile::share_file(&app, &path).await
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn setup_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };
    let open = MenuItem::with_id(app, "open", "Open Sendit", true, None::<&str>)?;
    let status = MenuItem::with_id(
        app,
        "status",
        "Listening on the local network",
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit Sendit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &open, &quit])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
    TrayIconBuilder::with_id("sendit")
        .icon(icon)
        .tooltip("Sendit · Listening on the local network")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn show_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_opener::init());
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let builder = builder.plugin(tauri_plugin_sendit_mobile::init());

    #[cfg(target_os = "android")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        bootstrap,
        open_received,
        android_folder::pick_android_folder,
        android_folder::read_android_archive,
        android_folder::remove_android_archive,
    ]);
    #[cfg(not(target_os = "android"))]
    let builder = builder.invoke_handler(tauri::generate_handler![bootstrap, open_received]);

    builder
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let fallback = app
                .path()
                .download_dir()
                .unwrap_or_else(|_| dir.clone())
                .join("Sendit");
            #[cfg(target_os = "ios")]
            let fallback = app
                .path()
                .document_dir()
                .unwrap_or_else(|_| dir.clone())
                .join("Received");
            #[cfg(target_os = "android")]
            let fallback = {
                app.manage(android_folder::FolderArchives::new(&dir.join("cache"))?);
                dir.join("files").join("Received")
            };
            let dev_origin = if cfg!(dev) {
                app.config()
                    .build
                    .dev_url
                    .as_ref()
                    .and_then(|url| url.origin().ascii_serialization().parse().ok())
            } else {
                None
            };
            let (app_state, port) =
                tauri::async_runtime::block_on(server::start(dir, fallback, dev_origin))?;
            app.manage(Runtime {
                app: app_state,
                port,
            });
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Err(error) = setup_tray(app.handle()) {
                eprintln!("Sendit system tray unavailable: {error}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.app_handle().tray_by_id("sendit").is_some()
                    && window.try_state::<Runtime>().is_some_and(|runtime| {
                        tauri::async_runtime::block_on(async {
                            runtime.app.settings.read().await.background
                        })
                    })
                {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let _ = (window, event);
        })
        .run(tauri::generate_context!())
        .expect("could not start Sendit");
}
