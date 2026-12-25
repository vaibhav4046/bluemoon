//! The parts of Explorer: which folder a window shows, and copy, move and
//! rename with the undo of Explorer.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::core::{w, Interface, HSTRING, PCWSTR, VARIANT};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFolderView, IPersistFolder2, IShellBrowser, IShellItem,
    IShellWindows, IWebBrowserApp, SHCreateItemFromParsingName, SHGetNameFromIDList,
    SHQueryRecycleBinW, SID_STopLevelBrowser, ShellWindows, FOFX_ADDUNDORECORD,
    FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NO_UI, FOF_RENAMEONCOLLISION, SHQUERYRBINFO,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetClassNameW};

use super::Work;

/// Explorer answers in some milliseconds, or it hangs.
const EXPLORER_LIMIT: Duration = Duration::from_secs(2);

/// Explorer objects need their own thread with this kind of COM.
fn on_com_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::sync::mpsc::Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: COM starts and ends on this thread, around all its use.
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let result = work();
        if started.is_ok() {
            unsafe { CoUninitialize() };
        }
        let _ = tx.send(result);
    });
    rx
}

/// The folder that this window shows. `None` for all other windows, and for a
/// place that is not on a disk ("This PC", a search).
pub fn folder_of(hwnd: isize) -> Option<PathBuf> {
    let mut class = [0u16; 32];
    // SAFETY: reads the class name into the buffer; a dead handle gives 0.
    let len = unsafe { GetClassNameW(HWND(hwnd as *mut _), &mut class) } as usize;
    if String::from_utf16_lossy(&class[..len]) != "CabinetWClass" {
        return None;
    }
    // SAFETY: COM calls on the COM thread; each result is checked.
    let found = on_com_thread(move || unsafe { find_folder(hwnd) });
    let path = found.recv_timeout(EXPLORER_LIMIT).ok()?.ok()??;
    path.is_dir().then_some(path)
}

unsafe fn find_folder(hwnd: isize) -> windows::core::Result<Option<PathBuf>> {
    let window = HWND(hwnd as *mut _);
    // One window can have many tabs. The one in front is the first.
    let tab = FindWindowExW(window, None, w!("ShellTabWindowClass"), PCWSTR::null()).ok();
    let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    for at in 0..all.Count()? {
        // A window that closes now gives an error. The others count.
        let Ok(item) = all.Item(&VARIANT::from(at)) else {
            continue;
        };
        let Ok(app) = item.cast::<IWebBrowserApp>() else {
            continue;
        };
        if app.HWND().map_or(0, |h| h.0) != hwnd {
            continue;
        }
        let services: IServiceProvider = item.cast()?;
        let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser)?;
        let own = browser.GetWindow()?;
        if own != window && tab != Some(own) {
            continue;
        }
        let view: IFolderView = browser.QueryActiveShellView()?.cast()?;
        let id = view.GetFolder::<IPersistFolder2>()?.GetCurFolder()?;
        let path = SHGetNameFromIDList(id, SIGDN_FILESYSPATH);
        CoTaskMemFree(Some(id as *const _));
        let Ok(path) = path else {
            return Ok(None);
        };
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        return Ok(text.ok().map(PathBuf::from));
    }
    Ok(None)
}

/// An owned copy of the work, for the COM thread.
enum Job {
    Rename(PathBuf, String),
    Copy(PathBuf, PathBuf, String),
    Move(Vec<PathBuf>, PathBuf),
    ToBin(PathBuf),
}

pub fn work(work: &Work) -> Result<(), String> {
    let job = match work {
        Work::Rename(from, name) => Job::Rename(from.to_path_buf(), name.to_string()),
        Work::Copy(from, home, name) => {
            Job::Copy(from.to_path_buf(), home.to_path_buf(), name.to_string())
        }
        Work::Move(items, home) => Job::Move(
            items.iter().map(|p| p.to_path_buf()).collect(),
            home.to_path_buf(),
        ),
    };
    run_job(job)
}

fn run_job(job: Job) -> Result<(), String> {
    // SAFETY: COM calls on the COM thread; each result is checked.
    on_com_thread(move || unsafe { do_job(&job) })
        .recv()
        .map_err(|_| "Windows did not answer".to_string())?
        .map_err(|e| format!("Windows says: {}", e.message()))
}

/// How many items the Recycle Bin of this drive has.
fn in_bin(path: &Path) -> Result<i64, String> {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure has its size and lives during the call.
    unsafe { SHQueryRecycleBinW(&HSTRING::from(path.as_os_str()), &mut info) }
        .map_err(|_| "this drive has no Recycle Bin".to_string())?;
    Ok(info.i64NumItems)
}

/// Move one small file to the Recycle Bin. A drive can be set to delete at
/// once, and Windows does not say so: then the file is put back.
pub fn to_bin(path: &Path) -> Result<(), String> {
    let old = std::fs::read(path).map_err(|e| e.to_string())?;
    let folder = path.parent().ok_or("the file has no folder")?;
    let before = in_bin(folder)?;
    let worked = run_job(Job::ToBin(path.to_path_buf()));
    if path.symlink_metadata().is_ok() {
        return Err(worked
            .err()
            .unwrap_or("Windows did not move the old version".into()));
    }
    if in_bin(folder).is_ok_and(|now| now > before) {
        return Ok(());
    }
    std::fs::write(path, old).map_err(|e| format!("the old version is lost: {e}"))?;
    Err("the old version did not go to the Recycle Bin".into())
}

unsafe fn item(path: &Path) -> windows::core::Result<IShellItem> {
    SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)
}

unsafe fn do_job(job: &Job) -> windows::core::Result<()> {
    let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
    // A name that appears in the last moment gives a second name, not a loss.
    operation.SetOperationFlags(
        FOF_NO_UI
            | FOF_ALLOWUNDO
            | FOFX_ADDUNDORECORD
            | FOFX_RECYCLEONDELETE
            | FOF_RENAMEONCOLLISION,
    )?;
    match job {
        Job::Rename(from, name) => {
            operation.RenameItem(&item(from)?, &HSTRING::from(name.as_str()), None)?;
        }
        Job::Copy(from, home, name) => {
            let name = HSTRING::from(name.as_str());
            operation.CopyItem(&item(from)?, &item(home)?, &name, None)?;
        }
        Job::ToBin(path) => operation.DeleteItem(&item(path)?, None)?,
        Job::Move(items, home) => {
            let home = item(home)?;
            for from in items {
                operation.MoveItem(&item(from)?, &home, PCWSTR::null(), None)?;
            }
        }
    }
    operation.PerformOperations()?;
    // Without a window, Windows leaves out what it cannot do and reports success.
    if operation.GetAnyOperationsAborted()?.as_bool() {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_ABORT,
            "a part of the work was not done",
        ));
    }
    Ok(())
}

/// Zip with the library of Windows. Its "tar" cannot write a name that the code page
/// of the PC does not have. A link is not followed.
const ZIP: &str = r"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$file = [IO.File]::Open($env:BM_ZIP, 'Create')
$zip = New-Object IO.Compression.ZipArchive($file, 'Create')
function Add-One($path, $name) {
    $item = Get-Item -LiteralPath $path -Force
    # A OneDrive file is also a reparse point. Only a link goes to another place.
    if ($item.LinkType -eq 'SymbolicLink' -or $item.LinkType -eq 'Junction') { return }
    if (-not $item.PSIsContainer) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $item.FullName, $name)
        return
    }
    $inside = @(Get-ChildItem -LiteralPath $path -Force)
    if (-not $inside) { [void]$zip.CreateEntry($name + '/') }
    foreach ($one in $inside) { Add-One $one.FullName ($name + '/' + $one.Name) }
}
try {
    foreach ($name in $env:BM_ITEMS.Split('|')) { Add-One (Join-Path (Get-Location).ProviderPath $name) $name }
} finally {
    $zip.Dispose()
    $file.Dispose()
}
";

/// Windows has its own program for zip files. `to` is an empty file.
pub fn zip(folder: &Path, items: &[PathBuf], to: &Path, stop: &AtomicBool) -> Result<(), String> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var_os("SystemRoot").ok_or("Windows has no folder")?;
    // "|" is in no file name. The names go in as data, never as a part of the script.
    let names: Vec<String> = items
        .iter()
        .filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .collect();
    let powershell = Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", ZIP])
        .env("BM_ZIP", to)
        .env("BM_ITEMS", names.join("|"))
        .current_dir(folder)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("the zip program does not start: {e}"))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("the zip file was not made".into()),
            Ok(None) if stop.load(Ordering::SeqCst) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::hands::STOPPED.into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(e.to_string()),
        }
    }
}
