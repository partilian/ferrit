#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use ferrit_core::{
    Activity, Answer, Column, Connection, EditTarget, Exported, Format, HistoryEntry, Kind, Object, ObjectKind, Opened, Origin, Plan, Routine, Row, RowChange, SavedRows, Settings, Snippet, Statement, Table,
    TableColumn, Workbench,
};
mod fonts;
#[cfg(all(windows, target_env = "gnu"))]
mod loader;
mod update;

use std::{path::PathBuf, sync::Arc};
use tauri::{Manager, State};

type Bench<'a> = State<'a, Arc<Workbench>>;
type Reply<T> = Result<T, String>;

/// Runs on a thread that may wait, so the window never does.
async fn wait<T: Send + 'static>(
    bench: Bench<'_>,
    f: impl FnOnce(&Workbench) -> anyhow::Result<T> + Send + 'static,
) -> Reply<T> {
    let bench = bench.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || f(&bench)).await;
    result.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn split(text: &str, kind: Kind) -> Vec<Statement> {
    ferrit_core::split(text, kind)
}

#[tauri::command]
async fn connections(bench: Bench<'_>) -> Reply<Vec<Connection>> {
    wait(bench, |b| b.connections()).await
}

#[tauri::command]
async fn save_connection(bench: Bench<'_>, connection: Connection, password: Option<String>) -> Reply<i64> {
    wait(bench, move |b| b.save_connection(&connection, password.as_deref())).await
}

#[tauri::command]
async fn delete_connection(bench: Bench<'_>, id: i64) -> Reply<()> {
    wait(bench, move |b| b.delete_connection(id)).await
}

#[tauri::command]
async fn test_connection(bench: Bench<'_>, connection: Connection, password: Option<String>) -> Reply<String> {
    wait(bench, move |b| b.test_connection(&connection, password)).await
}

#[tauri::command]
async fn open(bench: Bench<'_>, id: i64, password: Option<String>) -> Reply<Opened> {
    wait(bench, move |b| b.open(id, password)).await
}

#[tauri::command]
async fn close(bench: Bench<'_>, session: u64) -> Reply<()> {
    wait(bench, move |b| {
        b.close(session);
        Ok(())
    })
    .await
}

#[tauri::command]
async fn open_tab(bench: Bench<'_>, session: u64, schema: Option<String>) -> Reply<u64> {
    wait(bench, move |b| b.open_tab(session, schema)).await
}

#[tauri::command]
async fn close_tab(bench: Bench<'_>, tab: u64) -> Reply<()> {
    wait(bench, move |b| {
        b.close_tab(tab);
        Ok(())
    })
    .await
}

#[tauri::command]
async fn in_transaction(bench: Bench<'_>, tab: u64) -> Reply<bool> {
    wait(bench, move |b| b.in_transaction(tab)).await
}

#[tauri::command]
async fn catalog(bench: Bench<'_>, session: u64, schema: String) -> Reply<Vec<Table>> {
    wait(bench, move |b| b.catalog(session, schema)).await
}

#[tauri::command]
async fn export(
    bench: Bench<'_>,
    tab: u64,
    path: PathBuf,
    format: Format,
    columns: Vec<Column>,
    rows: Vec<Row>,
    more: bool,
) -> Reply<Exported> {
    wait(bench, move |b| b.export(tab, &path, format, &columns, &rows, more)).await
}

#[tauri::command]
async fn run(bench: Bench<'_>, tab: u64, sql: String, page: usize) -> Reply<Answer> {
    wait(bench, move |b| b.run(tab, &sql, page)).await
}

#[tauri::command]
async fn more(bench: Bench<'_>, tab: u64) -> Reply<Answer> {
    wait(bench, move |b| b.more(tab)).await
}

#[tauri::command]
async fn cancel(bench: Bench<'_>, tab: u64) -> Reply<()> {
    wait(bench, move |b| b.cancel(tab)).await
}

#[tauri::command]
async fn commit(bench: Bench<'_>, tab: u64) -> Reply<bool> {
    wait(bench, move |b| b.commit(tab)).await
}

#[tauri::command]
async fn rollback(bench: Bench<'_>, tab: u64) -> Reply<bool> {
    wait(bench, move |b| b.rollback(tab)).await
}

#[tauri::command]
async fn schemas(bench: Bench<'_>, session: u64) -> Reply<(Vec<String>, Option<String>)> {
    wait(bench, move |b| b.schemas(session)).await
}

#[tauri::command]
async fn use_schema(bench: Bench<'_>, tab: u64, schema: String) -> Reply<()> {
    wait(bench, move |b| b.use_schema(tab, schema)).await
}

#[tauri::command]
async fn objects(bench: Bench<'_>, session: u64, schema: String) -> Reply<Vec<Object>> {
    wait(bench, move |b| b.objects(session, schema)).await
}

#[tauri::command]
async fn table_columns(bench: Bench<'_>, session: u64, schema: String, table: String) -> Reply<Vec<TableColumn>> {
    wait(bench, move |b| b.table_columns(session, schema, table)).await
}

#[tauri::command]
async fn ddl(bench: Bench<'_>, session: u64, schema: String, name: String, kind: ObjectKind) -> Reply<String> {
    wait(bench, move |b| b.ddl(session, schema, name, kind)).await
}

#[tauri::command]
async fn routines(bench: Bench<'_>, session: u64, schema: String, name: String, kind: ObjectKind) -> Reply<Vec<Routine>> {
    wait(bench, move |b| b.routines(session, schema, name, kind)).await
}

#[tauri::command]
async fn edit_target(bench: Bench<'_>, tab: u64, origins: Vec<Option<Origin>>) -> Reply<EditTarget> {
    wait(bench, move |b| b.edit_target(tab, origins)).await
}

#[tauri::command]
async fn save_rows(bench: Bench<'_>, tab: u64, changes: Vec<RowChange>) -> Reply<SavedRows> {
    wait(bench, move |b| b.save_rows(tab, changes)).await
}

#[tauri::command]
async fn plan(bench: Bench<'_>, tab: u64, sql: String, measure: bool) -> Reply<Plan> {
    wait(bench, move |b| b.plan(tab, &sql, measure)).await
}

#[tauri::command]
async fn activity(bench: Bench<'_>, session: u64) -> Reply<Activity> {
    wait(bench, move |b| b.activity(session)).await
}

#[tauri::command]
async fn stop_session(bench: Bench<'_>, session: u64, key: String, id: String, disconnect: bool) -> Reply<()> {
    wait(bench, move |b| b.stop_session(session, key, &id, disconnect)).await
}

#[tauri::command]
async fn snippets(bench: Bench<'_>) -> Reply<Vec<Snippet>> {
    wait(bench, |b| b.snippets()).await
}

#[tauri::command]
async fn save_snippet(bench: Bench<'_>, snippet: Snippet) -> Reply<()> {
    wait(bench, move |b| b.save_snippet(&snippet)).await
}

#[tauri::command]
async fn delete_snippet(bench: Bench<'_>, id: i64) -> Reply<()> {
    wait(bench, move |b| b.delete_snippet(id)).await
}

#[tauri::command]
async fn history(bench: Bench<'_>, search: String, connection: String) -> Reply<Vec<HistoryEntry>> {
    wait(bench, move |b| b.history(&search, &connection)).await
}

#[tauri::command]
async fn clear_history(bench: Bench<'_>) -> Reply<()> {
    wait(bench, |b| b.clear_history()).await
}

#[tauri::command]
async fn settings(bench: Bench<'_>) -> Reply<Settings> {
    wait(bench, |b| b.settings()).await
}

#[tauri::command]
async fn save_settings(bench: Bench<'_>, settings: Settings) -> Reply<()> {
    wait(bench, move |b| b.save_settings(&settings)).await
}

/// Names of fonts for the editor.
#[tauri::command]
async fn fonts(bench: Bench<'_>) -> Reply<Vec<String>> {
    wait(bench, |_| Ok(fonts::monospaced())).await
}

/// The whole window is in English, so the messages of Windows inside it should be too,
/// such as those about a failed connection. On other systems they are English already.
fn speak_english() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetProcessPreferredUILanguages(flags: u32, languages: *const u16, count: *mut u32) -> i32;
        }
        const MUI_LANGUAGE_NAME: u32 = 8;
        // The list ends with an empty name. Should this fail, the messages stay as they are.
        let languages: Vec<u16> = "en-US\0\0".encode_utf16().collect();
        let mut count = 0;
        // SAFETY: both pointers are valid during the call, and the list ends as it has to
        unsafe { SetProcessPreferredUILanguages(MUI_LANGUAGE_NAME, languages.as_ptr(), &mut count) };
    }
}

/// For the uninstaller, when it deletes the connections too. Returns the exit code.
fn forget_passwords(identifier: &str) -> i32 {
    let folder = update::data_folder().or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join(identifier)));
    match folder {
        // Nothing was ever saved
        Some(folder) if !folder.join("ferrit.db").exists() => 0,
        Some(folder) => Workbench::new(&folder).and_then(|bench| bench.forget_passwords()).is_err() as i32,
        None => 1,
    }
}

/// There is no window yet that could show why Ferrit does not start.
fn give_up(reason: &str) -> ! {
    let text = format!("Ferrit cannot start: {reason}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: both texts end with a zero and live during the call
        unsafe { MessageBoxW(std::ptr::null_mut(), wide(&text).as_ptr(), wide("Ferrit").as_ptr(), MB_ICONERROR) };
    }
    eprintln!("{text}");
    std::process::exit(1)
}

fn main() {
    speak_english();
    // The texts of the tabs are kept by WebView2. They belong to the connections, so
    // another data folder needs its own.
    if let Some(folder) = update::data_folder() {
        // SAFETY: no other thread is running yet
        unsafe { std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", folder.join("webview")) };
    }
    let context: tauri::Context = tauri::generate_context!();
    if std::env::args().any(|arg| arg == "--forget-passwords") {
        std::process::exit(forget_passwords(&context.config().identifier));
    }
    #[cfg(all(windows, target_env = "gnu"))]
    if let Some(folder) = update::data_folder().or_else(|| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(&context.config().identifier))) {
        loader::keep_in(folder);
    }
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Found::default())
        .setup(|app| {
            // Another folder is handy for tests and for a portable copy
            let folder = match update::data_folder() {
                Some(folder) => folder,
                None => app.path().app_data_dir()?,
            };
            match Workbench::new(&folder) {
                Ok(bench) => app.manage(Arc::new(bench)),
                Err(error) => give_up(&format!("its folder {} cannot be used. {error:#}", folder.display())),
            };
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            split, connections, save_connection, delete_connection, test_connection, open, close, open_tab, close_tab,
            run, more, cancel, in_transaction, catalog, export, commit, rollback, schemas, use_schema, objects, table_columns, ddl, routines, edit_target, save_rows, plan, activity, stop_session, snippets, save_snippet, delete_snippet, history, clear_history, settings, save_settings, fonts,
            update::about, update::check_update, update::download_update, update::install_update, update::open_release_page
        ])
        .run(context);
    if let Err(error) = result {
        give_up(&format!("{error}. It needs the Microsoft Edge WebView2 Runtime, which is a part of Windows 11."));
    }
}
