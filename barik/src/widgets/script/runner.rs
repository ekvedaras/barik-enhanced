//! Runs widget scripts with `/bin/bash -c` in their own process group, so stopping
//! one also stops what it started (`hc events`, `sleep`, pipelines).

use super::model::DEFAULT_PATH;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const POLL_TIMEOUT: Duration = Duration::from_secs(10);

fn shell(command: &str) -> Command {
    let home = crate::config::home();
    let mut c = Command::new("/bin/bash");
    c.args(["-c", command]).env("PATH", DEFAULT_PATH).env("HOME", &home).current_dir(&home).stdin(Stdio::null());
    c
}

/// Click actions: started and forgotten. Their output goes to the bar's log.
pub fn run_detached(command: &str) {
    match shell(command).process_group(0).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("barik: [script] could not run {command}: {e}"),
    }
}

/// Stdout of one successful run, killed with its process group after 10 s.
pub fn poll(name: &str, command: &str) -> Option<Vec<u8>> {
    match crate::cmd::run_command(shell(command), POLL_TIMEOUT) {
        Ok(out) if out.ok() => Some(out.stdout),
        Ok(out) => {
            eprintln!("barik: [script.{name}] exited with status {}, keeping the last items", out.status);
            None
        }
        Err(e) => {
            eprintln!("barik: [script.{name}] {e}, keeping the last items");
            None
        }
    }
}

struct StreamState {
    stopped: bool,
    pid: Option<libc::pid_t>,
}

/// Keeps one stream script running and hands every non-blank stdout line to `on_line`.
/// When the script exits it restarts after 1 s, doubling to 60 s; a run that lasted a
/// minute resets the delay. Dropping the handle kills the script.
pub struct Stream {
    state: Arc<(Mutex<StreamState>, Condvar)>,
}

impl Stream {
    pub fn start(name: String, command: String, on_line: impl Fn(&[u8]) + Send + 'static) -> Stream {
        let state = Arc::new((Mutex::new(StreamState { stopped: false, pid: None }), Condvar::new()));
        let s = state.clone();
        std::thread::Builder::new()
            .name(format!("barik-script-{name}"))
            .spawn(move || stream_loop(&name, &command, &s, &on_line))
            .expect("spawn script stream thread");
        Stream { state }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.stopped = true;
        if let Some(pid) = st.pid {
            unsafe { libc::kill(-pid, libc::SIGTERM) };
        }
        wake.notify_all();
    }
}

fn stream_loop(name: &str, command: &str, state: &(Mutex<StreamState>, Condvar), on_line: &dyn Fn(&[u8])) {
    let (lock, wake) = state;
    let mut delay = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        run_stream_once(name, command, lock, on_line);
        if started.elapsed() >= Duration::from_secs(60) {
            delay = Duration::from_secs(1);
        }
        let st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.stopped {
            return;
        }
        eprintln!("barik: [script.{name}] stream exited, restarting in {} s", delay.as_secs());
        let (st, _) = wake.wait_timeout_while(st, delay, |s| !s.stopped).unwrap_or_else(|e| e.into_inner());
        if st.stopped {
            return;
        }
        delay = (delay * 2).min(Duration::from_secs(60));
    }
}

fn run_stream_once(name: &str, command: &str, lock: &Mutex<StreamState>, on_line: &dyn Fn(&[u8])) {
    let mut child = {
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.stopped {
            return;
        }
        match shell(command).stdout(Stdio::piped()).process_group(0).spawn() {
            Ok(child) => {
                st.pid = Some(child.id() as libc::pid_t);
                child
            }
            Err(e) => {
                eprintln!("barik: [script.{name}] could not run {command}: {e}");
                return;
            }
        }
    };
    let pid = child.id() as libc::pid_t;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            if line.iter().any(|b| !matches!(b, b' ' | b'\r' | b'\n')) {
                on_line(&line);
            }
            line.clear();
        }
    }
    // The script may have exited while a child it started keeps running.
    unsafe { libc::kill(-pid, libc::SIGTERM) };
    let status = child.wait();
    lock.lock().unwrap_or_else(|e| e.into_inner()).pid = None;
    if let Ok(s) = status {
        if !s.success() {
            eprintln!("barik: [script.{name}] stream exited with {s}");
        }
    }
}
