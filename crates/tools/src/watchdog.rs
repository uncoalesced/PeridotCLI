// Engineered by uncoalesced
//! Run a spawned child with a total timeout and an optional idle-output timeout.
//! The call always returns, even when a background process keeps the pipes open.

use std::io::Read;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MAX_PIPE_BYTES: usize = 2 * 1024 * 1024;
/// After the child is gone, stop collecting once the pipes have been quiet this long.
const HELD_QUIET: Duration = Duration::from_secs(1);

pub enum Stop {
    Exited(ExitStatus),
    TimedOut,
    Idle,
}

pub struct Outcome {
    pub stop: Stop,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Another process still had a pipe open when we stopped reading.
    pub held: bool,
}

#[derive(Default)]
struct Sink {
    buf: Vec<u8>,
    clipped: bool,
    /// The result was taken; a surviving background writer is read and discarded.
    closed: bool,
}

struct Pipe {
    sink: Arc<Mutex<Sink>>,
    thread: JoinHandle<()>,
}

impl Pipe {
    fn drain(src: Option<impl Read + Send + 'static>, start: Instant, last: Arc<AtomicU64>) -> Self {
        let sink = Arc::new(Mutex::new(Sink::default()));
        let shared = sink.clone();
        let thread = std::thread::spawn(move || {
            let Some(mut src) = src else { return };
            let mut chunk = [0u8; 8192];
            loop {
                let n = match src.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                // Bytes past the cap are dropped, but they still count as activity.
                last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                let Ok(mut s) = shared.lock() else { break };
                if s.closed {
                    continue;
                }
                let take = n.min(MAX_PIPE_BYTES.saturating_sub(s.buf.len()));
                s.buf.extend_from_slice(&chunk[..take]);
                s.clipped |= take < n;
            }
        });
        Self { sink, thread }
    }

    fn take(&self) -> Vec<u8> {
        let Ok(mut s) = self.sink.lock() else { return Vec::new() };
        s.closed = true;
        let mut buf = std::mem::take(&mut s.buf);
        if s.clipped {
            buf.extend_from_slice(b"\n...[output exceeded 2 MB pipe cap]");
        }
        buf
    }
}

/// Wait for `child`, killing its process tree after `total`, or after `idle` with no output.
pub fn wait(child: &mut Child, total: Duration, idle: Option<Duration>) -> Result<Outcome, String> {
    let start = Instant::now();
    let last = Arc::new(AtomicU64::new(0));
    let out = Pipe::drain(child.stdout.take(), start, last.clone());
    let err = Pipe::drain(child.stderr.take(), start, last.clone());
    let quiet_for = || start.elapsed().saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));

    let stop = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Stop::Exited(s);
        }
        let timed_out = start.elapsed() > total;
        if timed_out || idle.is_some_and(|limit| quiet_for() >= limit) {
            // Kill the whole tree: grandchildren would otherwise hold the pipes open.
            crate::kill_process_tree(child);
            break if timed_out { Stop::TimedOut } else { Stop::Idle };
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    let gone = Instant::now();
    let held = loop {
        if out.thread.is_finished() && err.thread.is_finished() {
            break false;
        }
        // shortcut: a background job that prints again after a quiet second is not captured;
        // add job handles if the model ever needs to read it later.
        if gone.elapsed() >= HELD_QUIET && (quiet_for() >= HELD_QUIET || start.elapsed() > total) {
            break true;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Outcome { stop, stdout: out.take(), stderr: err.take(), held })
}
