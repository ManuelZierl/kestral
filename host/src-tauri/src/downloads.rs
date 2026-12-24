//! Desktop webview downloads: destination selection and progress events.
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::webview::DownloadEvent;
use tauri::{Emitter, Manager, Runtime};

pub(crate) const HOST_DOWNLOAD_EVENT: &str = "host-download:event";

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum HostDownloadEvent {
    Requested {
        file_name: String,
        directory: String,
    },
    Finished {
        file_name: String,
        directory: String,
        success: bool,
    },
    Failed {
        file_name: String,
        error: String,
    },
}

fn download_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("download")
        .to_string()
}

fn available_download_path(
    directory: &Path,
    file_name: &str,
    is_reserved: impl Fn(&Path) -> bool,
) -> PathBuf {
    let requested = Path::new(file_name);
    let stem = requested
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("download");
    let extension = requested
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty());
    let initial = directory.join(file_name);
    if !initial.exists() && !is_reserved(&initial) {
        return initial;
    }
    for suffix in 1..10_000 {
        let candidate = match extension {
            Some(extension) => directory.join(format!("{stem} ({suffix}).{extension}")),
            None => directory.join(format!("{stem} ({suffix})")),
        };
        if !candidate.exists() && !is_reserved(&candidate) {
            return candidate;
        }
    }
    let suffix = uuid::Uuid::new_v4().simple();
    match extension {
        Some(extension) => directory.join(format!("{stem}-{suffix}.{extension}")),
        None => directory.join(format!("{stem}-{suffix}")),
    }
}

fn emit_download_event<R: Runtime>(webview: &tauri::Webview<R>, event: HostDownloadEvent) {
    if let Err(error) = webview.emit(HOST_DOWNLOAD_EVENT, event) {
        eprintln!("failed to emit host download event: {error}");
    }
}

type PendingDownloads = BTreeMap<String, VecDeque<PathBuf>>;

fn reserve_download(pending: &mut PendingDownloads, url: String, path: PathBuf) {
    pending.entry(url).or_default().push_back(path);
}

fn take_download(
    pending: &mut PendingDownloads,
    url: &str,
    completed_path: Option<&Path>,
) -> Option<PathBuf> {
    let queue = pending.get_mut(url)?;
    let path = completed_path
        .and_then(|completed| queue.iter().position(|reserved| reserved == completed))
        .and_then(|index| queue.remove(index))
        .or_else(|| queue.pop_front());
    if queue.is_empty() {
        pending.remove(url);
    }
    path
}

/// Save every webview download under the downloads directory without replacing
/// an existing file, and tell the frontend what happened to it.
pub(crate) fn handler(
    app: &tauri::App,
) -> impl Fn(tauri::Webview, DownloadEvent<'_>) -> bool + Send + Sync + 'static {
    let download_directory = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Downloads")))
        .map_err(|error| format!("resolve download directory failed: {error}"));
    let pending = Arc::new(Mutex::new(PendingDownloads::new()));
    move |webview, event| match event {
        DownloadEvent::Requested { url, destination } => {
            let requested_name = download_file_name(destination);
            let directory = match &download_directory {
                Ok(directory) => directory,
                Err(error) => {
                    emit_download_event(
                        &webview,
                        HostDownloadEvent::Failed {
                            file_name: requested_name,
                            error: error.clone(),
                        },
                    );
                    return false;
                }
            };
            if let Err(error) = std::fs::create_dir_all(directory) {
                emit_download_event(
                    &webview,
                    HostDownloadEvent::Failed {
                        file_name: requested_name,
                        error: format!("create download directory failed: {error}"),
                    },
                );
                return false;
            }
            let selected = match pending.lock() {
                Ok(mut pending) => {
                    let selected =
                        available_download_path(directory, &requested_name, |candidate| {
                            pending.values().flatten().any(|path| path == candidate)
                        });
                    reserve_download(&mut pending, url.to_string(), selected.clone());
                    selected
                }
                Err(_) => {
                    emit_download_event(
                        &webview,
                        HostDownloadEvent::Failed {
                            file_name: requested_name,
                            error: "download state lock poisoned".to_string(),
                        },
                    );
                    return false;
                }
            };
            let file_name = download_file_name(&selected);
            *destination = selected;
            emit_download_event(
                &webview,
                HostDownloadEvent::Requested {
                    file_name,
                    directory: directory.display().to_string(),
                },
            );
            true
        }
        DownloadEvent::Finished { url, path, success } => {
            let reserved = pending
                .lock()
                .ok()
                .and_then(|mut pending| take_download(&mut pending, url.as_str(), path.as_deref()));
            let selected = path.or(reserved);
            emit_download_event(
                &webview,
                HostDownloadEvent::Finished {
                    file_name: selected
                        .as_deref()
                        .map(download_file_name)
                        .unwrap_or_else(|| "download".to_string()),
                    directory: selected
                        .as_deref()
                        .and_then(Path::parent)
                        .map(|directory| directory.display().to_string())
                        .unwrap_or_else(|| "the download directory".to_string()),
                    success,
                },
            );
            true
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests;
