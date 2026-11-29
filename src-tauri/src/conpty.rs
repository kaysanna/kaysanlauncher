//! Run a console program inside a hidden pseudo-console (ConPTY) and read what it
//! draws. Zift only shows its progress bars when it's attached to a console, so the
//! launcher gives it one and keeps a small screen model of the output.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList,
    UpdateProcThreadAttribute, WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const WIDTH: i16 = 200;
const HEIGHT: i16 = 3000;

// ─────────────────────────── screen model ───────────────────────────

/// Just enough of a terminal to follow ConPTY's output: text, CR/LF, cursor moves
/// and erases. Colours and modes are ignored.
#[derive(Default)]
pub struct Screen {
    rows: Vec<Vec<char>>,
    r: usize,
    c: usize,
    saved: (usize, usize),
    state: State,
    params: String,
    pending: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Text,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

impl Screen {
    fn row(&mut self) -> &mut Vec<char> {
        while self.rows.len() <= self.r {
            self.rows.push(Vec::new());
        }
        &mut self.rows[self.r]
    }

    fn put(&mut self, ch: char) {
        let c = self.c;
        let row = self.row();
        while row.len() < c {
            row.push(' ');
        }
        if c < row.len() {
            row[c] = ch;
        } else {
            row.push(ch);
        }
        self.c += 1;
    }

    fn csi(&mut self, fin: char) {
        let p: Vec<usize> = self.params.trim_start_matches('?').split(';').map(|s| s.parse().unwrap_or(0)).collect();
        let n = |i: usize| p.get(i).copied().filter(|&v| v > 0).unwrap_or(1);
        match fin {
            'H' | 'f' => {
                self.r = n(0) - 1;
                self.c = n(1) - 1;
            }
            'A' => self.r = self.r.saturating_sub(n(0)),
            'B' => self.r += n(0),
            'C' => self.c += n(0),
            'D' => self.c = self.c.saturating_sub(n(0)),
            'G' => self.c = n(0) - 1,
            'd' => self.r = n(0) - 1,
            'K' => {
                let c = self.c;
                let mode = p.first().copied().unwrap_or(0);
                let row = self.row();
                match mode {
                    0 => row.truncate(c),
                    1 => row.iter_mut().take(c + 1).for_each(|x| *x = ' '),
                    _ => row.clear(),
                }
            }
            'J' => match p.first().copied().unwrap_or(0) {
                0 => {
                    let (r, c) = (self.r, self.c);
                    self.row().truncate(c);
                    self.rows.truncate(r + 1);
                }
                _ => self.rows.clear(),
            },
            'X' => {
                let (c, k) = (self.c, n(0));
                let row = self.row();
                for x in row.iter_mut().skip(c).take(k) {
                    *x = ' ';
                }
            }
            _ => {} // colours (m), modes (h/l), titles…
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        // Decode only complete UTF-8; keep a split character for the next chunk.
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(s) => s.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => self.pending.len(),
        };
        let text: String = String::from_utf8_lossy(&self.pending[..valid]).into_owned();
        self.pending.drain(..valid);
        for ch in text.chars() {
            match self.state {
                State::Text => match ch {
                    '\x1b' => self.state = State::Esc,
                    '\r' => self.c = 0,
                    '\n' => self.r += 1,
                    '\x08' => self.c = self.c.saturating_sub(1),
                    '\t' => self.c = (self.c / 8 + 1) * 8,
                    c if (c as u32) < 0x20 || c == '\x7f' => {}
                    c => self.put(c),
                },
                State::Esc => {
                    self.state = State::Text;
                    match ch {
                        '[' => {
                            self.params.clear();
                            self.state = State::Csi;
                        }
                        ']' => self.state = State::Osc,
                        '7' => self.saved = (self.r, self.c),
                        '8' => (self.r, self.c) = self.saved,
                        _ => {}
                    }
                }
                State::Csi => {
                    if ('\x40'..='\x7e').contains(&ch) {
                        self.csi(ch);
                        self.state = State::Text;
                    } else {
                        self.params.push(ch);
                    }
                }
                State::Osc => match ch {
                    '\x07' => self.state = State::Text,
                    '\x1b' => self.state = State::OscEsc,
                    _ => {}
                },
                State::OscEsc => self.state = if ch == '\\' { State::Text } else { State::Osc },
            }
        }
    }

    /// The screen as lines, trailing spaces and empty tail removed.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.rows.iter().map(|r| r.iter().collect::<String>().trim_end().to_string()).collect();
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out
    }
}

// ─────────────────────────── running ───────────────────────────

fn quote(arg: &OsStr) -> String {
    let s = arg.to_string_lossy();
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return s.into_owned();
    }
    // Windows argv rules: backslashes before a quote are doubled.
    let mut out = String::from('"');
    let mut slashes = 0;
    for ch in s.chars() {
        match ch {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Run `exe args…` in `cwd` under a hidden pseudo-console. `on_screen` gets the
/// current screen lines (at most four times a second). Returns the exit code and
/// the final screen.
pub fn run(exe: &Path, args: &[&OsStr], cwd: &Path, mut on_screen: impl FnMut(&[String])) -> Result<(i32, Vec<String>), String> {
    unsafe {
        let (mut in_read, mut in_write, mut out_read, mut out_write): (HANDLE, HANDLE, HANDLE, HANDLE) =
            (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if CreatePipe(&mut in_read, &mut in_write, std::ptr::null(), 0) == 0
            || CreatePipe(&mut out_read, &mut out_write, std::ptr::null(), 0) == 0
        {
            return Err("Couldn't create pipes for the console.".into());
        }
        let mut hpc: HPCON = 0 as HPCON;
        let hr = CreatePseudoConsole(COORD { X: WIDTH, Y: HEIGHT }, in_read, out_write, 0, &mut hpc);
        // The pseudo-console holds its own copies of these ends.
        CloseHandle(in_read);
        CloseHandle(out_write);
        if hr != 0 {
            CloseHandle(in_write);
            CloseHandle(out_read);
            return Err(format!("Couldn't create a console (0x{hr:08x})."));
        }

        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut attr_buf = vec![0u8; size];
        let attrs = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        let cleanup_pc = |hpc: HPCON, a: HANDLE, b: HANDLE| {
            ClosePseudoConsole(hpc);
            CloseHandle(a);
            CloseHandle(b);
        };
        if InitializeProcThreadAttributeList(attrs, 1, 0, &mut size) == 0
            || UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const core::ffi::c_void,
                std::mem::size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
        {
            cleanup_pc(hpc, in_write, out_read);
            return Err("Couldn't attach the console.".into());
        }
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        // Without this the child would inherit this process's redirected std handles
        // and write there instead of to the pseudo-console.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.lpAttributeList = attrs;
        let mut line = quote(exe.as_os_str());
        for a in args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        let mut cmd: Vec<u16> = wide(OsStr::new(&line));
        let cwd_w = wide(cwd.as_os_str());
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            std::ptr::null(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            cwd_w.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(attrs);
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            cleanup_pc(hpc, in_write, out_read);
            return Err(format!("Couldn't start {}: {e}", exe.display()));
        }
        CloseHandle(pi.hThread);

        // ConPTY blocks the program if its output isn't read, so a thread drains it.
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let reader = out_read as usize;
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16384];
            loop {
                let mut n = 0u32;
                let ok = ReadFile(reader as HANDLE, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut());
                if ok == 0 || n == 0 || tx.send(buf[..n as usize].to_vec()).is_err() {
                    break;
                }
            }
            // The reader owns the output pipe and closes it once the console is gone.
            CloseHandle(reader as HANDLE);
        });

        let mut screen = Screen::default();
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut exited_at: Option<Instant> = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => screen.feed(&bytes),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if last.elapsed() >= Duration::from_millis(250) {
                on_screen(&screen.lines());
                last = Instant::now();
            }
            if exited_at.is_none() && WaitForSingleObject(pi.hProcess, 0) == WAIT_OBJECT_0 {
                exited_at = Some(Instant::now());
            }
            // After the program exits, give the console a moment to flush its last frame.
            if exited_at.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
                break;
            }
        }
        let mut code = 0u32;
        GetExitCodeProcess(pi.hProcess, &mut code);
        CloseHandle(pi.hProcess);
        // Closing the console can wait on unrelated processes that happen to hold its
        // handles, so it runs in the background; whatever it still flushes is read
        // for a short moment.
        let hpc_raw = hpc as usize;
        std::thread::spawn(move || ClosePseudoConsole(hpc_raw as HPCON));
        let until = Instant::now() + Duration::from_millis(500);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(bytes) => screen.feed(&bytes),
                Err(_) => break,
            }
        }
        CloseHandle(in_write);
        let lines = screen.lines();
        on_screen(&lines);
        Ok((code as i32, lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_follows_redraws() {
        let mut s = Screen::default();
        s.feed(b"\x1b[?25l\x1b[2J\x1b[HChecking...\r\nApplying: [##---] 10%");
        s.feed("\r\x1b[KApplying: [####-] 4".as_bytes());
        s.feed(b"2%  1.2 GiB\x1b]0;title\x07");
        // ConPTY often repaints only changed cells.
        s.feed(b"\x1b[2;20H7");
        assert_eq!(s.lines(), vec!["Checking...", "Applying: [####-] 47%  1.2 GiB"]);
    }

    #[test]
    fn runs_a_console_program() {
        let (code, lines) = run(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            &[OsStr::new("/c"), OsStr::new("echo hello there & exit 3")],
            Path::new(r"C:\Windows"),
            |_| {},
        )
        .unwrap();
        assert_eq!(code, 3);
        assert!(lines.iter().any(|l| l.contains("hello there")), "{lines:?}");
    }
}
