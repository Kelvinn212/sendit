use serde::Serialize;
use std::path::Path;
use tauri::{
    plugin::{self, PluginHandle, TauriPlugin},
    AppHandle, Manager, Runtime,
};

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_sendit_mobile);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    plugin::Builder::new("sendit-mobile")
        .setup(|app, api| {
            #[cfg(target_os = "ios")]
            let handle = api.register_ios_plugin(init_plugin_sendit_mobile)?;
            #[cfg(target_os = "android")]
            let handle = api.register_android_plugin("app.sendit.mobile", "SenditMobilePlugin")?;
            app.manage(Mobile(handle));
            Ok(())
        })
        .build()
}

struct Mobile<R: Runtime>(PluginHandle<R>);

#[derive(Serialize)]
struct ShareFile<'a> {
    path: &'a Path,
}

pub async fn share_file<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
    app.state::<Mobile<R>>()
        .0
        .run_mobile_plugin_async("shareFile", ShareFile { path })
        .await
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "android")]
pub async fn package_folder<R: Runtime>(
    app: &AppHandle<R>,
    destination: &Path,
) -> Result<Option<String>, String> {
    use serde::Deserialize;

    #[derive(Serialize)]
    struct FolderDestination<'a> {
        path: &'a Path,
    }

    #[derive(Deserialize)]
    struct FolderSelection {
        name: Option<String>,
    }

    let selected: FolderSelection = app
        .state::<Mobile<R>>()
        .0
        .run_mobile_plugin_async("packageFolder", FolderDestination { path: destination })
        .await
        .map_err(|error| error.to_string())?;
    Ok(selected.name)
}
