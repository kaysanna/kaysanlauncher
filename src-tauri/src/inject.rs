//! Loading extra DLLs (XXMI / 3DMigoto mods and the like) into the game.
//!
//! The play scripts start the game through each server's own patcher, so the launcher
//! can't start the process itself. Instead it waits for the game's process (inside the
//! chosen game folder) to appear, waits until the Windows loader has set it up, then has
//! the process call `LoadLibraryW` on each DLL. That is early enough for 3DMigoto, which
//! hooks Direct3D before the game creates its device. The launcher already runs as admin,
//! so it can open the game even though the patcher starts it elevated.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InjectDll {
    pub path: String,
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

/// XXMI's ZZMI importer DLL, if XXMI Launcher is installed in its default folder.
pub fn xxmi_zzmi() -> Option<String> {
    let appdata = std::env::var_os("APPDATA")?;
    let dll = PathBuf::from(appdata).join(r"XXMI Launcher\ZZMI\d3d11.dll");
    dll.is_file().then(|| dll.display().to_string())
}

/// Checks a DLL the player picked: it must exist and be a 64-bit Windows DLL, since both
/// games are 64-bit and a 32-bit DLL can't load into them.
pub fn check_dll(path: &Path) -> Result<(), String> {
    let name = path.display();
    let bytes = std::fs::read(path).map_err(|e| format!("{name} can't be read: {e}"))?;
    let pe = (bytes.len() >= 0x40 && &bytes[..2] == b"MZ")
        .then(|| u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize)
        .filter(|&o| bytes.len() >= o + 0x18 && &bytes[o..o + 4] == b"PE\0\0")
        .ok_or_else(|| format!("{name} isn't a Windows DLL."))?;
    let machine = u16::from_le_bytes([bytes[pe + 4], bytes[pe + 5]]);
    let characteristics = u16::from_le_bytes([bytes[pe + 22], bytes[pe + 23]]);
    if machine != 0x8664 {
        return Err(format!("{name} is a 32-bit DLL. The game is 64-bit, so it needs the 64-bit version."));
    }
    if characteristics & 0x2000 == 0 {
        return Err(format!("{name} is a program, not a DLL."));
    }
    Ok(())
}

/// 3DMigoto (XXMI) reads `[Loader] target` from the d3dx.ini next to its DLL and refuses to
/// load into any other process. XXMI Launcher rewrites that line for the game it starts
/// (the official `ZenlessZoneZero.exe`), so for the private-server client it has to point at
/// `image` while the DLL loads. Returns the file's original text to put back afterwards, or
/// None when there is no such file or it already targets `image`.
pub fn retarget_3dmigoto(dll: &Path, image: &str) -> Option<(PathBuf, String)> {
    let ini = dll.parent()?.join("d3dx.ini");
    let text = std::fs::read_to_string(&ini).ok()?;
    let mut in_loader = false;
    let mut changed = false;
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') {
            in_loader = t.eq_ignore_ascii_case("[loader]");
        } else if in_loader && !changed {
            if let Some((key, value)) = t.split_once('=') {
                if key.trim().eq_ignore_ascii_case("target") {
                    changed = true;
                    let value = value.trim().replace('/', "\\").to_lowercase();
                    let want = image.to_lowercase();
                    if value == want || value.ends_with(&format!("\\{want}")) {
                        return None;
                    }
                    let eol = if line.ends_with("\r\n") { "\r\n" } else if line.ends_with('\n') { "\n" } else { "" };
                    out.push_str(&format!("target = {image}{eol}"));
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    if !changed {
        return None;
    }
    std::fs::write(&ini, out).ok()?;
    Some((ini, text))
}

/// Waits up to `timeout` for the game (`image` inside `folder`) to start, then loads each
/// DLL into it. Returns one line per DLL for the log. `stop` ends the wait early.
pub fn inject_when_started(image: &str, folder: &str, dlls: &[PathBuf], timeout: Duration, stop: &dyn Fn() -> bool) -> Vec<String> {
    // Point any 3DMigoto config at this game for the load, and put it back afterwards.
    let restore: Vec<(PathBuf, String)> = dlls.iter().filter_map(|d| retarget_3dmigoto(d, image)).collect();
    let lines = inject_inner(image, folder, dlls, timeout, stop);
    for (ini, text) in restore {
        let _ = std::fs::write(ini, text);
    }
    lines
}

fn inject_inner(image: &str, folder: &str, dlls: &[PathBuf], timeout: Duration, stop: &dyn Fn() -> bool) -> Vec<String> {
    let start = Instant::now();
    let pid = loop {
        if let Some(pid) = crate::procs::game_pid(image, folder) {
            break pid;
        }
        if stop() || start.elapsed() > timeout {
            return vec![format!("DLL injection skipped: {image} didn't start within {}s.", timeout.as_secs())];
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // A process created suspended (as patchers do) has no module list until the loader
    // has run; LoadLibraryW only works after that.
    while !sys::loader_ready(pid) {
        if stop() || start.elapsed() > timeout {
            return vec![format!("DLL injection skipped: {image} never finished starting.")];
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    dlls.iter()
        .map(|dll| match sys::load_into(pid, dll) {
            Ok(()) => format!("Loaded {} into the game.", dll.display()),
            Err(e) => format!("Couldn't load {} into the game: {e}", dll.display()),
        })
        .collect()
}

mod sys {
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE};
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// True once the process's module list includes kernel32.dll.
    pub fn loader_ready(pid: u32) -> bool {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid);
            if snap as isize == -1 {
                return false;
            }
            let mut m: MODULEENTRY32W = std::mem::zeroed();
            m.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
            let mut ok = Module32FirstW(snap, &mut m) != 0;
            let mut found = false;
            while ok && !found {
                let len = m.szModule.iter().position(|&c| c == 0).unwrap_or(m.szModule.len());
                found = String::from_utf16_lossy(&m.szModule[..len]).eq_ignore_ascii_case("kernel32.dll");
                ok = Module32NextW(snap, &mut m) != 0;
            }
            CloseHandle(snap);
            found
        }
    }

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Has the process call LoadLibraryW(dll) on a new thread and waits for it.
    pub fn load_into(pid: u32, dll: &Path) -> Result<(), String> {
        let path = wide(&dll.display().to_string());
        let bytes = path.len() * 2;
        unsafe {
            let access = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE;
            let proc = OpenProcess(access, 0, pid);
            if proc.is_null() {
                return Err(format!("the game couldn't be opened (error {})", GetLastError()));
            }
            let proc = Handle(proc);
            // kernel32 sits at the same address in every process of a session, so our
            // LoadLibraryW address is valid in the game too.
            let k32 = GetModuleHandleW(wide("kernel32.dll").as_ptr());
            let load = GetProcAddress(k32, b"LoadLibraryW\0".as_ptr()).ok_or("LoadLibraryW wasn't found")?;
            let mem = VirtualAllocEx(proc.0, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            if mem.is_null() {
                return Err(format!("memory couldn't be reserved in the game (error {})", GetLastError()));
            }
            let result = (|| {
                if WriteProcessMemory(proc.0, mem, path.as_ptr().cast(), bytes, std::ptr::null_mut()) == 0 {
                    return Err(format!("the DLL path couldn't be written (error {})", GetLastError()));
                }
                let start: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 = std::mem::transmute(load);
                let thread = CreateRemoteThread(proc.0, std::ptr::null(), 0, Some(start), mem, 0, std::ptr::null_mut());
                if thread.is_null() {
                    return Err(format!("the game refused a new thread (error {})", GetLastError()));
                }
                let thread = Handle(thread);
                if WaitForSingleObject(thread.0, 20_000) != WAIT_OBJECT_0 {
                    return Err("the DLL took longer than 20 seconds to load".into());
                }
                let mut code = 0u32;
                GetExitCodeThread(thread.0, &mut code);
                // The thread's exit code is the low half of the HMODULE; 0 means it failed.
                if code == 0 {
                    return Err("Windows couldn't load it (a missing dependency, or the DLL refused to load)".into());
                }
                Ok(())
            })();
            // Only free the path once the thread is done with it.
            VirtualFreeEx(proc.0, mem, 0, MEM_RELEASE);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    #[test]
    fn check_dll_accepts_64_bit_dlls_only() {
        let sys32 = PathBuf::from(std::env::var("SystemRoot").unwrap());
        assert!(check_dll(&sys32.join(r"System32\version.dll")).is_ok());
        assert!(check_dll(&sys32.join(r"SysWOW64\version.dll")).unwrap_err().contains("32-bit"));
        assert!(check_dll(&sys32.join(r"System32\PING.EXE")).unwrap_err().contains("program"));
        assert!(check_dll(&sys32.join(r"win.ini")).unwrap_err().contains("isn't a Windows DLL"));
    }

    /// Starts a copy of PING in a temp folder and loads a system DLL it doesn't use into it.
    #[test]
    fn loads_a_dll_into_a_started_process() {
        let dir = std::env::temp_dir().join(format!("kl-inject-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = format!("klinject{}.exe", std::process::id());
        let exe = dir.join(&image);
        let sys32 = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        std::fs::copy(sys32.join("PING.EXE"), &exe).unwrap();
        let folder = dir.display().to_string();
        let image2 = image.clone();
        let waiter = std::thread::spawn(move || {
            inject_when_started(&image2, &folder, &[sys32.join("version.dll")], Duration::from_secs(20), &|| false)
        });
        std::thread::sleep(Duration::from_millis(300));
        let mut child = Command::new(&exe).args(["-n", "20", "127.0.0.1"]).creation_flags(0x0800_0000).stdout(Stdio::null()).spawn().unwrap();
        let lines = waiter.join().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("Loaded "), "{lines:?}");
    }

    #[test]
    fn retargets_3dmigoto_only_while_loading() {
        let dir = std::env::temp_dir().join(format!("kl-3dm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("d3dx.ini");
        let original = "[Loader]\r\n; Target process to load into:\r\ntarget = ZenlessZoneZero.exe\r\nmodule = d3d11.dll\r\n\r\n[System]\r\ntarget = keep.exe\r\n";
        std::fs::write(&ini, original).unwrap();
        let dll = dir.join("d3d11.dll");
        let (path, saved) = retarget_3dmigoto(&dll, "ZenlessZoneZeroBeta.exe").expect("rewritten");
        assert_eq!(saved, original);
        let now = std::fs::read_to_string(&path).unwrap();
        assert_eq!(now, original.replace("target = ZenlessZoneZero.exe", "target = ZenlessZoneZeroBeta.exe"));
        // Already pointing at the game: left alone.
        assert!(retarget_3dmigoto(&dll, "zenlesszonezerobeta.exe").is_none());
        // The whole wait puts the original back, even when the game never starts.
        std::fs::write(&ini, original).unwrap();
        inject_when_started("klnosuchgame.exe", r"C:\nowhere", &[dll.clone()], Duration::from_millis(30), &|| false);
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), original);
        // No d3dx.ini: nothing to do.
        assert!(retarget_3dmigoto(&std::env::temp_dir().join("nope").join("d3d11.dll"), "x.exe").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gives_up_when_the_game_never_starts() {
        let lines = inject_when_started("klnosuchgame.exe", r"C:\nowhere", &[PathBuf::from(r"C:\x.dll")], Duration::from_millis(50), &|| false);
        assert!(lines[0].contains("didn't start"));
    }
}
