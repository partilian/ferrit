//! WebView2Loader.dll inside the program, so that ferrit.exe needs no file next to it.
//!
//! With the GNU toolchain the DLL cannot be linked statically, and Windows would refuse to
//! start a program whose DLL is missing. So Ferrit defines the two functions that are used
//! itself. They write the DLL to the user's folder and pass the call on.

use std::{
    ffi::{CString, c_void},
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

static DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/WebView2Loader.dll"));
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static MODULE: OnceLock<Result<usize, i32>> = OnceLock::new();

type Create = unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> i32;
type Version = unsafe extern "system" fn(*const u16, *mut *mut u16) -> i32;

/// Where the DLL is going to be. Call this before the window opens.
pub fn keep_in(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The file with exactly the bytes of the DLL. Its name depends on them, because another
/// version of Ferrit may be using its own one at this moment.
fn file(folder: &Path) -> io::Result<PathBuf> {
    let hash = DLL.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3));
    let path = folder.join(format!("WebView2Loader-{hash:016x}.dll"));
    let there = || fs::read(&path).is_ok_and(|bytes| bytes == DLL);
    if !there() {
        fs::create_dir_all(folder)?;
        let part = folder.join(format!("WebView2Loader-{}.part", std::process::id()));
        fs::write(&part, DLL)?;
        if let Err(error) = fs::rename(&part, &path) {
            let _ = fs::remove_file(&part);
            // Another window may have been faster
            if !there() {
                return Err(error);
            }
        }
    }
    Ok(path)
}

fn code(error: &io::Error) -> i32 {
    // HRESULT_FROM_WIN32, or E_FAIL
    error.raw_os_error().map_or(0x8000_4005_u32 as i32, |code| (code as u32 & 0xffff | 0x8007_0000) as i32)
}

fn load() -> Result<usize, i32> {
    let folders = FOLDER.get().cloned().into_iter().chain([std::env::temp_dir().join("ferrit")]);
    let mut last = 0x8000_4005_u32 as i32;
    for folder in folders {
        let path = match file(&folder).and_then(std::path::absolute) {
            Ok(path) => path,
            Err(error) => {
                last = code(&error);
                continue;
            }
        };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path ends with a zero. The module stays loaded.
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if !module.is_null() {
            return Ok(module as usize);
        }
        last = code(&io::Error::last_os_error());
    }
    Err(last)
}

fn function(name: &str) -> Result<unsafe extern "system" fn() -> isize, i32> {
    let module = (*MODULE.get_or_init(load))?;
    let name = CString::new(name).expect("a name without zeros");
    // SAFETY: the module is loaded and the name ends with a zero
    unsafe { GetProcAddress(module as _, name.as_ptr().cast()) }.ok_or(0x8000_4005_u32 as i32)
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(browser: *const u16, data: *const u16, options: *mut c_void, handler: *mut c_void) -> i32 {
    match function("CreateCoreWebView2EnvironmentWithOptions") {
        // SAFETY: this is the type of the function in WebView2.h, and the caller's values are passed on
        Ok(function) => unsafe { std::mem::transmute::<_, Create>(function)(browser, data, options, handler) },
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(browser: *const u16, version: *mut *mut u16) -> i32 {
    match function("GetAvailableCoreWebView2BrowserVersionString") {
        // SAFETY: as above
        Ok(function) => unsafe { std::mem::transmute::<_, Version>(function)(browser, version) },
        Err(code) => code,
    }
}

// Calls to a DLL may also go through pointers with these names. When both kinds are here, the
// linker does not look into the import library any more.
#[unsafe(no_mangle)]
#[used]
#[allow(non_upper_case_globals)]
pub static __imp_CreateCoreWebView2EnvironmentWithOptions: Create = CreateCoreWebView2EnvironmentWithOptions;
#[unsafe(no_mangle)]
#[used]
#[allow(non_upper_case_globals)]
pub static __imp_GetAvailableCoreWebView2BrowserVersionString: Version = GetAvailableCoreWebView2BrowserVersionString;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dll_is_written_once_and_repaired() {
        let folder = std::env::temp_dir().join(format!("ferrit-loader-{}", std::process::id()));
        let path = file(&folder).unwrap();
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(file(&folder).unwrap(), path);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        fs::write(&path, b"broken").unwrap();
        file(&folder).unwrap();
        assert!(fs::read(&path).unwrap() == DLL);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }
}
