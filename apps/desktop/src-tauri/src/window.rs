//! Window and download surface (desktop shell): main-window construction
//! (zoom-hotkey polyfill and download interception attached to the
//! WebviewBuilder) + download destination disambiguation.

use std::path::{Path, PathBuf};

use tauri::path::BaseDirectory;
use tauri::webview::DownloadEvent;
use tauri::{Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

pub(crate) fn main_window<R: Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<tauri::WebviewWindow<R>> {
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("sandtable")
        .inner_size(1280.0, 840.0)
        .zoom_hotkeys_enabled(true)
        .on_download(|webview, event| match event {
            DownloadEvent::Requested { destination, .. } => {
                let name = destination
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "download".to_owned());
                *destination = download_destination(&download_dir(webview.app_handle()), &name);
                true
            }
            DownloadEvent::Finished { success, .. } => {
                // The headless walkthrough (desktop smoke script) relies on
                // this line to tell whether the download really landed on
                // disk; the string itself stays byte-identical.
                eprintln!("下载{success}");
                false
            }
            _ => false,
        });
    window.build()
}

/// Download directory: if Download resolution fails (no XDG download
/// directory), fall back to home/Downloads; create the directory if missing
/// — WebKit writes to a nonexistent directory fail outright.
pub(crate) fn download_dir<R: Runtime>(app: &tauri::AppHandle<R>) -> PathBuf {
    let dir = app
        .path()
        .resolve("", BaseDirectory::Download)
        .unwrap_or_else(|_| {
            let mut p = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
            p.push("Downloads");
            p
        });
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Download destination: add a sequence number on name collisions; never
/// silently overwrite a previously exported artifact.
pub(crate) fn download_destination(dir: &Path, name: &str) -> PathBuf {
    // Everything before the first dot is the stem; for a name like
    // days.tar.gz only the last extension is treated as the extension
    let (stem, ext) = match name.split_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), Some(e.to_owned())),
        _ => (name.to_owned(), None),
    };
    let mut n = 0u32;
    loop {
        let cand = if n == 0 {
            dir.join(name)
        } else {
            dir.join(match &ext {
                Some(e) => format!("{stem} ({n}).{e}"),
                None => format!("{stem} ({n})"),
            })
        };
        if !cand.exists() {
            return cand;
        }
        n += 1;
    }
}
