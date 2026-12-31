//! Looks for a newer version on GitHub and installs it, only when the user says so.
//! The updater accepts nothing that is not signed with the key of Ferrit.

use serde::Serialize;
use std::{ffi::OsString, path::PathBuf, sync::Mutex, time::Duration};
use tauri::{AppHandle, State, ipc::Channel};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The update that was found last, and its installer once it is here.
#[derive(Default)]
pub struct Found(Mutex<Option<(Update, Option<Vec<u8>>)>>);

#[derive(Serialize)]
pub struct News {
    version: String,
    notes: String,
}

#[derive(Serialize)]
pub struct About {
    version: String,
    /// A copy from the zip file is replaced by hand.
    installed: bool,
}

fn installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").exists())
}

/// Next to a copy that was not installed, this folder keeps everything together.
const PORTABLE: &str = "ferrit-data";

/// The folder that somebody has chosen with `--data=folder`, `FERRIT_DATA` or by creating
/// the folder `ferrit-data` next to the program.
pub fn data_folder() -> Option<PathBuf> {
    let named = std::env::args_os().find_map(|arg| Some(PathBuf::from(arg.to_str()?.strip_prefix("--data=")?)));
    named.or_else(|| std::env::var_os("FERRIT_DATA").map(PathBuf::from)).or_else(|| {
        let folder = std::env::current_exe().ok()?.with_file_name(PORTABLE);
        (folder.is_dir() && !installed()).then_some(folder)
    })
}

#[tauri::command]
pub fn about(app: AppHandle) -> About {
    About { version: app.package_info().version.to_string(), installed: installed() }
}

#[tauri::command]
pub async fn check_update(app: AppHandle, found: State<'_, Found>) -> Result<Option<News>, String> {
    let mut builder = app.updater_builder().timeout(Duration::from_secs(20));
    // The installer starts Ferrit again, but without the variables of this process
    if std::env::args_os().all(|arg| !arg.to_string_lossy().starts_with("--data=")) {
        if let Some(folder) = std::env::var_os("FERRIT_DATA") {
            // A slash would begin an option of the installer
            let mut arg = OsString::from("\"--data=");
            arg.push(folder.to_string_lossy().replace('/', "\\").trim_end_matches('\\'));
            arg.push("\"");
            builder = builder.installer_arg(arg);
        }
    }
    let mut update = builder.build().map_err(text)?.check().await.map_err(text)?;
    if let Some(update) = &mut update {
        // Enough for the few lines above, not for a download over a slow line
        update.timeout = None;
    }
    let news = update.as_ref().map(|u| News { version: u.version.clone(), notes: u.body.clone().unwrap_or_default() });
    *found.0.lock().unwrap() = update.map(|update| (update, None));
    Ok(news)
}

/// Reports how much is here, in percent.
#[tauri::command]
pub async fn download_update(found: State<'_, Found>, progress: Channel<u64>) -> Result<(), String> {
    let update = found.0.lock().unwrap().as_ref().map(|(update, _)| update.clone()).ok_or("there is no update")?;
    let mut got = 0;
    let mut last = 0;
    let bytes = update.download(
        |chunk, total| {
            got += chunk as u64;
            let percent = total.filter(|total| *total > 0).map_or(0, |total| got * 100 / total);
            if percent != last {
                last = percent;
                let _ = progress.send(percent);
            }
        },
        || {},
    );
    let bytes = bytes.await.map_err(text)?;
    *found.0.lock().unwrap() = Some((update, Some(bytes)));
    Ok(())
}

/// Ends Ferrit when it works. The caller has made sure that nothing gets lost.
#[tauri::command]
pub async fn install_update(found: State<'_, Found>) -> Result<(), String> {
    if !installed() {
        return Err("this copy of Ferrit was not installed, replace it by hand".into());
    }
    if other_windows() {
        return Err("Close the other windows of Ferrit first. The update would end them.".into());
    }
    let (update, bytes) = match found.0.lock().unwrap().as_ref() {
        Some((update, Some(bytes))) => (update.clone(), bytes.clone()),
        _ => return Err("the update is not downloaded".into()),
    };
    update.install(bytes).map_err(text)
}

/// Opens the page of the latest release in the browser of the user.
#[tauri::command]
pub fn open_release_page() -> Result<(), String> {
    let page = "https://github.com/partilian/ferrit/releases/latest";
    std::process::Command::new("explorer.exe").arg(page).spawn().map(drop).map_err(|e| e.to_string())
}

fn text(error: tauri_plugin_updater::Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        let more = error.to_string();
        if !text.contains(&more) {
            text = format!("{text}: {more}");
        }
        cause = error.source();
    }
    text
}

/// Whether this program runs a second time. The installer would end that one too, together
/// with its open transactions.
#[cfg(windows)]
fn other_windows() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        },
    };
    let path = |id: u32| {
        // SAFETY: the handle is checked and closed, and the length is that of the buffer
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if process.is_null() {
                return None;
            }
            let mut name = [0u16; 32768];
            let mut length = name.len() as u32;
            let known = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut length);
            CloseHandle(process);
            (known != 0).then(|| String::from_utf16_lossy(&name[..length as usize]).to_lowercase())
        }
    };
    let own = std::process::id();
    let Some(program) = path(own) else { return false };
    // SAFETY: the snapshot is checked and closed, and the entry knows its size
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        let mut found = false;
        while more && !found {
            found = entry.th32ProcessID != own && path(entry.th32ProcessID).as_ref() == Some(&program);
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

#[cfg(not(windows))]
fn other_windows() -> bool {
    false
}
