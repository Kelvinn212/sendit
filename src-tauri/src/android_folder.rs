use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{ipc::Response, AppHandle, State};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use uuid::Uuid;

pub struct FolderArchives(tempfile::TempDir);

impl FolderArchives {
    pub fn new(cache: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(cache)?;
        tempfile::Builder::new()
            .prefix("sendit-folders-")
            .tempdir_in(cache)
            .map(Self)
    }

    fn file(&self, id: Uuid) -> PathBuf {
        self.0.path().join(id.to_string())
    }
}

#[derive(Serialize)]
pub struct Archive {
    id: Uuid,
    name: String,
    size: u64,
}

#[tauri::command]
pub async fn pick_android_folder(
    app: AppHandle,
    archives: State<'_, FolderArchives>,
) -> Result<Option<Archive>, String> {
    let id = Uuid::new_v4();
    let path = archives.file(id);
    match tauri_plugin_sendit_mobile::package_folder(&app, &path).await {
        Ok(Some(name)) => {
            let size = tokio::fs::metadata(path)
                .await
                .map_err(|error| error.to_string())?
                .len();
            Ok(Some(Archive { id, name, size }))
        }
        Ok(None) => Ok(None),
        Err(error) => {
            let _ = tokio::fs::remove_file(path).await;
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn read_android_archive(
    archives: State<'_, FolderArchives>,
    id: String,
    offset: u64,
    length: usize,
) -> Result<Response, String> {
    let id = Uuid::parse_str(&id).map_err(|_| "Invalid folder archive".to_string())?;
    if length > crate::transfer::CHUNK {
        return Err("Invalid archive chunk".into());
    }
    let mut file = tokio::fs::File::open(archives.file(id))
        .await
        .map_err(|error| error.to_string())?;
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(|error| error.to_string())?;
    let mut chunk = vec![0; length];
    file.read_exact(&mut chunk)
        .await
        .map_err(|error| error.to_string())?;
    Ok(Response::new(chunk))
}

#[tauri::command]
pub async fn remove_android_archive(
    archives: State<'_, FolderArchives>,
    id: String,
) -> Result<(), String> {
    let id = Uuid::parse_str(&id).map_err(|_| "Invalid folder archive".to_string())?;
    match tokio::fs::remove_file(archives.file(id)).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
