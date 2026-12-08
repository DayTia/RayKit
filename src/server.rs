//! Lifecycle for one V-Ray render server explicitly started by this application.
//! No service, router, firewall, or privilege changes. TCP readiness uses the
//! Windows owner-PID table, not stdout heuristics or active network requests.

use crate::core::{RenderSampler, RenderTelemetry};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// The standard V-Ray DR2 port. Older DR uses a different default; the chosen
/// port is always sent explicitly and must match the other V-Ray endpoints.
pub const DEFAULT_PORT: u16 = 20209;
pub const MAX_IDLE_CLOSE_MINUTES: u16 = 240;
pub const NORMAL_IDLE_EXIT_MESSAGE: &str =
    "V-Ray exited normally with idle auto-close enabled. Automatic restart skipped.";
pub const SERVER_STOP_NOTICE: &str = "Stop and Restart terminate only this RayKit-owned V-Ray process and can interrupt active renders.";
pub const SERVER_EXPOSURE_NOTICE: &str = "V-Ray starts a network listener. RayKit does not open router or firewall ports or test remote access.";

const WATCH_TICK: Duration = Duration::from_millis(100);
const LISTENER_SAMPLE: Duration = Duration::from_millis(600);
const RESTART_DELAY: Duration = Duration::from_secs(3);
const STABLE_UPTIME: Duration = Duration::from_secs(30);
const MAX_FAST_RESTARTS: u8 = 3;
const LOG_LINES: usize = 240;
const LOG_LINE_BYTES: usize = 2048;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerConfig {
    pub executable: PathBuf,
    pub port: u16,
    pub auto_restart: bool,
    /// 0 leaves the V-Ray default (disabled); positive values are passed in minutes.
    pub idle_close_minutes: u16,
    pub assets_cache: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerPhase {
    Stopped,
    Starting,
    /// Owned child exists. Its TCP listener was not confirmed.
    Running,
    /// Native TCP table reports LISTEN on the selected port for this PID.
    Listening,
    Stopping,
    RestartWait,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerSnapshot {
    pub phase: ServerPhase,
    pub pid: Option<u32>,
    pub port: u16,
    pub message: Option<String>,
}

impl Default for ServerSnapshot {
    fn default() -> Self {
        Self {
            phase: ServerPhase::Stopped,
            pid: None,
            port: DEFAULT_PORT,
            message: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerActivity {
    Waiting,
    ReceivingScene,
    PreparingScene,
    FrameStarted,
    RaysReported,
}

/// Classify only explicit statements from the owned V-Ray worker. The node
/// may be quiet for an extended period, and a file size is not a throughput sample.
fn reported_activity(line: &str) -> Option<ServerActivity> {
    use ServerActivity::*;
    let (stamp, tail) = line.strip_prefix('[')?.split_once("] [")?;
    if !stamp.contains('|') { return None; }
    let (memory, body) = tail.split_once("] ")?;
    if !memory.ends_with(" MB") && !memory.ends_with(" GB") { return None; }
    let body = body.trim_start();
    if body.starts_with("Running as render server node - waiting for requests on port ") {
        return Some(Waiting);
    }
    if let Some(body) = body.strip_prefix("Receiving ")
        && body.to_ascii_lowercase().contains(".vrscene ")
    {
        return Some(ReceivingScene);
    }
    if body == "Preparing renderer..." || body.starts_with("Preparing scene for rendering...") {
        return Some(PreparingScene);
    }
    if let Some(frame) = body.strip_prefix("Starting frame ").and_then(|s| s.strip_suffix('.'))
        && frame.parse::<i32>().is_ok()
    {
        return Some(FrameStarted);
    }
    if body.strip_prefix("Camera rays: ").and_then(|s| s.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok()).is_some_and(|n| n > 0)
    {
        return Some(RaysReported);
    }
    None
}

#[derive(Default)]
struct LogRing {
    current_run: u64,
    revision: u64,
    lines: VecDeque<String>,
    activity: Option<(ServerActivity, Instant)>,
}

impl LogRing {
    fn push(&mut self, line: String) {
        if self.lines.len() == LOG_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        self.revision = self.revision.wrapping_add(1);
    }
}

enum Action {
    Start(ServerConfig),
    Stop,
    Restart,
}

/// A nonblocking controller for one direct child. Commands are accepted on
/// the UI thread but spawning, process queries, and termination run on a worker.
pub struct ServerController {
    sender: Option<SyncSender<Action>>,
    quit: Arc<AtomicBool>,
    snapshot: Arc<Mutex<ServerSnapshot>>,
    logs: Arc<Mutex<LogRing>>,
    telemetry: Arc<Mutex<Option<RenderTelemetry>>>,
    worker: Option<JoinHandle<()>>,
}

impl Default for ServerController {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerController {
    pub fn new() -> Self {
        let snapshot = Arc::new(Mutex::new(ServerSnapshot::default()));
        let logs = Arc::new(Mutex::new(LogRing::default()));
        let quit = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(12);
        let worker_snapshot = Arc::clone(&snapshot);
        let worker_logs = Arc::clone(&logs);
        let worker_quit = Arc::clone(&quit);
        let telemetry = Arc::new(Mutex::new(None));
        let worker_telemetry = Arc::clone(&telemetry);
        let worker = thread::Builder::new()
            .name("raykit-server".into())
            .spawn(move || {
                Worker::new(worker_snapshot, worker_logs, worker_telemetry).run(receiver, &worker_quit);
            });
        match worker {
            Ok(worker) => Self {
                sender: Some(sender),
                quit,
                snapshot,
                logs,
                telemetry,
                worker: Some(worker),
            },
            Err(error) => {
                set_lock(
                    &snapshot,
                    ServerSnapshot {
                        phase: ServerPhase::Failed,
                        message: Some(format!(
                            "Could not start the server control worker: {error}."
                        )),
                        ..ServerSnapshot::default()
                    },
                );
                Self {
                    sender: None,
                    quit,
                    snapshot,
                    logs,
                    telemetry,
                    worker: None,
                }
            }
        }
    }

    pub fn start(&self, configuration: ServerConfig) -> Result<(), String> {
        if configuration.port == 0 {
            return Err("Choose a TCP port from 1 to 65535.".into());
        }
        if configuration.idle_close_minutes > MAX_IDLE_CLOSE_MINUTES {
            return Err(format!(
                "Choose an idle timeout from 1 to {MAX_IDLE_CLOSE_MINUTES} minutes, or turn it off."
            ));
        }
        if !is_vendor_name(&configuration.executable) {
            return Err("Select the installed V-Ray Standalone executable.".into());
        }
        self.send(Action::Start(configuration))
    }

    pub fn stop(&self) -> Result<(), String> {
        self.send(Action::Stop)
    }

    pub fn restart(&self) -> Result<(), String> {
        self.send(Action::Restart)
    }

    pub fn snapshot(&self) -> ServerSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub(crate) fn telemetry(&self) -> Option<RenderTelemetry> {
        self.telemetry.try_lock().ok().and_then(|sample| *sample)
    }

    /// Call after log_revision changes, rather than each paint cycle.
    pub fn recent_logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .lines
            .iter()
            .cloned()
            .collect()
    }

    pub fn activity(&self) -> Option<(ServerActivity, Duration)> {
        self.logs.lock().unwrap_or_else(|error| error.into_inner()).activity
            .map(|(activity, timestamp)| (activity, timestamp.elapsed()))
    }

    pub fn log_revision(&self) -> u64 {
        self.logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .revision
    }

    fn send(&self, action: Action) -> Result<(), String> {
        let Some(sender) = &self.sender else {
            return Err("The server control worker is unavailable.".into());
        };
        sender.try_send(action).map_err(|reason| match reason {
            TrySendError::Full(_) => "Server controls are busy. Try again in a moment.".into(),
            TrySendError::Disconnected(_) => "The server control worker has stopped.".into(),
        })
    }
}

impl Drop for ServerController {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        self.sender.take();
        // Normal exit requests termination of the owned process. Do not hang
        // the window forever on an OS call or unresponsive drive.
        if let Some(worker) = self.worker.take() {
            let until = Instant::now() + Duration::from_millis(1200);
            while !worker.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

fn set_lock<T>(lock: &Mutex<T>, value: T) {
    *lock.lock().unwrap_or_else(|error| error.into_inner()) = value;
}

fn is_vendor_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    #[cfg(windows)]
    return name.eq_ignore_ascii_case("vray.exe");
    #[cfg(not(windows))]
    return name == "vray" || name == "vray.bin";
}

#[derive(Clone, Copy)]
enum StopAction {
    Stop,
    Restart,
}

struct Running {
    child: Child,
    sampler: RenderSampler,
    started: Instant,
    next_listener_check: Instant,
    after_exit: Option<StopAction>,
    poll_failed: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) || self.child.kill().is_err() {
            return;
        }
        let until = Instant::now() + Duration::from_millis(850);
        while Instant::now() < until {
            match self.child.try_wait() {
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                _ => break,
            }
        }
    }
}

struct Worker {
    snapshot: Arc<Mutex<ServerSnapshot>>,
    logs: Arc<Mutex<LogRing>>,
    telemetry: Arc<Mutex<Option<RenderTelemetry>>>,
    running: Option<Running>,
    config: Option<ServerConfig>,
    auto_restart_at: Option<Instant>,
    fast_restarts: u8,
}

impl Worker {
    fn new(snapshot: Arc<Mutex<ServerSnapshot>>, logs: Arc<Mutex<LogRing>>, telemetry: Arc<Mutex<Option<RenderTelemetry>>>) -> Self {
        Self {
            snapshot,
            logs,
            telemetry,
            running: None,
            config: None,
            auto_restart_at: None,
            fast_restarts: 0,
        }
    }

    fn run(mut self, commands: Receiver<Action>, quit: &AtomicBool) {
        while !quit.load(Ordering::Acquire) {
            match commands.recv_timeout(WATCH_TICK) {
                Ok(action) if !quit.load(Ordering::Acquire) => self.handle(action),
                Ok(_) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !quit.load(Ordering::Acquire) {
                self.tick();
            }
        }
        self.auto_restart_at = None;
        // Running's guard only terminates the Child handle we created.
        self.running.take();
    }

    fn handle(&mut self, action: Action) {
        match action {
            Action::Start(config) => {
                if self.running.is_some() || self.auto_restart_at.is_some() {
                    self.log("Server is already running, stopping, or waiting to restart.");
                    return;
                }
                self.config = Some(config);
                self.fast_restarts = 0;
                self.launch();
            }
            Action::Stop => self.request_stop(StopAction::Stop),
            Action::Restart => {
                if self.config.is_none() {
                    self.log("Start the server before requesting a restart.");
                } else {
                    self.fast_restarts = 0;
                    self.request_stop(StopAction::Restart);
                }
            }
        }
    }

    fn publish(&self, phase: ServerPhase, pid: Option<u32>, message: impl Into<String>) {
        set_lock(
            &self.snapshot,
            ServerSnapshot {
                phase,
                pid,
                port: self
                    .config
                    .as_ref()
                    .map_or(DEFAULT_PORT, |config| config.port),
                message: Some(message.into()),
            },
        );
    }

    fn log(&self, line: impl Into<String>) {
        self.logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(line.into());
    }

    fn fail(&self, message: String) {
        self.log(&message);
        self.publish(
            ServerPhase::Failed,
            self.running.as_ref().map(|running| running.child.id()),
            message,
        );
    }

    fn launch(&mut self) {
        let Some(config) = self.config.clone() else {
            return;
        };
        self.publish(ServerPhase::Starting, None, "Starting V-Ray Standalone…");
        let executable = match validated_executable(&config.executable) {
            Ok(path) => path,
            Err(error) => {
                self.fail(error);
                return;
            }
        };
        if let Listener::Other(pid) = observe_listener(config.port, None) {
            self.fail(format!(
                "TCP port {} is already in use by PID {pid}. RayKit did not start or control that process.",
                config.port,
            ));
            return;
        }
        let run_id = {
            let mut logs = self.logs.lock().unwrap_or_else(|error| error.into_inner());
            logs.current_run = logs.current_run.wrapping_add(1);
            logs.activity = None;
            logs.push(format!("Starting V-Ray server on port {}.", config.port));
            if config.idle_close_minutes > 0 {
                logs.push(format!(
                    "V-Ray idle auto-close: {} min.",
                    config.idle_close_minutes
                ));
            }
            logs.current_run
        };
        let mut command = server_command(&executable, config.port, config.idle_close_minutes);
        if let Some(cache) = &config.assets_cache {
            if !cache.is_absolute() {
                self.fail("The portable render server cache must use a full path.".into());
                return;
            }
            if let Err(error) = fs::create_dir_all(cache) {
                self.fail(format!("Could not prepare the portable render server cache: {error}."));
                return;
            }
            command.env("VRAY_ASSETS_CACHE_PATH", cache);
            self.log("Using the portable RayKit folder for this server's asset cache.");
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.fail(format!(
                    "Could not launch V-Ray: {error}. Check the selected installation."
                ));
                return;
            }
        };
        set_lock(&self.telemetry, None);
        let mut process = Running {
            sampler: RenderSampler::new(child.id()),
            child,
            started: Instant::now(),
            next_listener_check: Instant::now(),
            after_exit: None,
            poll_failed: false,
        };
        let pid = process.child.id();
        let stdout = process.child.stdout.take();
        let stderr = process.child.stderr.take();
        match (stdout, stderr) {
            (Some(stdout), Some(stderr)) => {
                for result in [
                    attach_log_reader(stdout, "", Arc::clone(&self.logs), run_id),
                    attach_log_reader(stderr, "stderr: ", Arc::clone(&self.logs), run_id),
                ] {
                    if let Err(error) = result {
                        self.log(format!("Could not capture a V-Ray log stream: {error}."));
                    }
                }
            }
            _ => self.log("V-Ray standard streams were not available."),
        }
        self.running = Some(process);
        self.log(format!("Owned V-Ray process started (PID {pid})."));
        self.publish(
            ServerPhase::Running,
            Some(pid),
            "Process started; local TCP listening not yet verified.",
        );
    }

    fn request_stop(&mut self, action: StopAction) {
        let cancelled = self.auto_restart_at.take().is_some();
        let Some(process) = &mut self.running else {
            match action {
                StopAction::Stop => {
                    if cancelled {
                        self.log("Cancelled the scheduled automatic restart.");
                    }
                    self.publish(
                        ServerPhase::Stopped,
                        None,
                        "No owned V-Ray process is running.",
                    );
                }
                StopAction::Restart => self.launch(),
            }
            return;
        };
        process.after_exit = Some(action);
        let pid = process.child.id();
        // Only the direct child handle is used. No target PID or image-name
        // lookup is used for process termination.
        if !matches!(process.child.try_wait(), Ok(Some(_))) {
            if let Err(error) = process.child.kill() {
                if !matches!(process.child.try_wait(), Ok(Some(_))) {
                    // Keep after_exit set, even on failure: a later natural
                    // exit must not trigger a surprise automatic restart.
                    process.after_exit = Some(StopAction::Stop);
                    self.fail(format!(
                        "Could not stop owned PID {pid}: {error}. The process may still be running."
                    ));
                    return;
                }
            }
        }
        self.log(format!("Stopping owned V-Ray process (PID {pid})."));
        self.publish(
            ServerPhase::Stopping,
            Some(pid),
            "Waiting for the owned process to exit…",
        );
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some(process) = &mut self.running {
            match process.child.try_wait() {
                Ok(Some(status)) => self.on_exit(status, now),
                Ok(None) => {
                    if process.after_exit.is_none() {
                        process.sampler.update(&process.child, &self.telemetry);
                    }
                    if process.started.elapsed() >= STABLE_UPTIME {
                        self.fast_restarts = 0;
                    }
                    if process.after_exit.is_none() && now >= process.next_listener_check {
                        process.next_listener_check = now + LISTENER_SAMPLE;
                        process.poll_failed = false;
                        let pid = process.child.id();
                        let port = self
                            .config
                            .as_ref()
                            .map_or(DEFAULT_PORT, |config| config.port);
                        self.check_listener(port, pid);
                    }
                }
                Err(error) => {
                    if !process.poll_failed {
                        process.poll_failed = true;
                        self.fail(format!(
                            "Could not read the owned V-Ray process status: {error}."
                        ));
                    }
                }
            }
        } else if self.auto_restart_at.is_some_and(|time| now >= time) {
            self.auto_restart_at = None;
            self.launch();
        }
    }

    fn check_listener(&self, port: u16, pid: u32) {
        match observe_listener(port, Some(pid)) {
            Listener::Owned => self.publish(
                ServerPhase::Listening, Some(pid),
                format!("Owned TCP listener observed on port {port}. Remote reachability was not tested."),
            ),
            Listener::Other(other) => self.publish(
                ServerPhase::Running, Some(pid),
                format!("Port {port} is listening under PID {other}, not this RayKit-owned process."),
            ),
            Listener::Absent => self.publish(
                ServerPhase::Running, Some(pid),
                format!("V-Ray is running; no owned listener was found on TCP port {port}."),
            ),
            Listener::Unknown => self.publish(
                ServerPhase::Running, Some(pid),
                "V-Ray is running; local TCP ownership could not be verified.",
            ),
        }
    }

    fn on_exit(&mut self, status: ExitStatus, now: Instant) {
        let Some(process) = self.running.take() else {
            return;
        };
        set_lock(&self.telemetry, None);
        let pid = process.child.id();
        let action = process.after_exit;
        self.log(format!("Owned V-Ray process (PID {pid}) exited: {status}."));
        match action {
            Some(StopAction::Stop) => {
                self.publish(ServerPhase::Stopped, None, "V-Ray server stopped.");
            }
            Some(StopAction::Restart) => self.launch(),
            None if self.config.as_ref().is_some_and(|config| {
                clean_exit_after_idle_interval(
                    status.success(),
                    now.saturating_duration_since(process.started),
                    config.idle_close_minutes,
                )
            }) =>
            {
                self.log(NORMAL_IDLE_EXIT_MESSAGE);
                self.publish(ServerPhase::Stopped, None, NORMAL_IDLE_EXIT_MESSAGE);
            }
            None if self
                .config
                .as_ref()
                .is_some_and(|config| config.auto_restart)
                && self.fast_restarts < MAX_FAST_RESTARTS =>
            {
                self.fast_restarts += 1;
                self.auto_restart_at = Some(now + RESTART_DELAY);
                let message = format!(
                    "V-Ray exited unexpectedly. Restarting in {} seconds (attempt {}/{}).",
                    RESTART_DELAY.as_secs(),
                    self.fast_restarts,
                    MAX_FAST_RESTARTS,
                );
                self.log(&message);
                self.publish(ServerPhase::RestartWait, None, message);
            }
            None => {
                let limit = self
                    .config
                    .as_ref()
                    .is_some_and(|config| config.auto_restart);
                let detail = if limit {
                    " Automatic retries paused after repeated early exits."
                } else {
                    ""
                };
                self.fail(format!(
                    "V-Ray exited unexpectedly ({status}).{detail} Check the in-app log."
                ));
            }
        }
    }
}

fn clean_exit_after_idle_interval(success: bool, uptime: Duration, idle_minutes: u16) -> bool {
    // The renderer owns and observes idleness. We infer only an eligible clean
    // exit, not whether idle or another normal vendor shutdown was the cause.
    success && idle_minutes > 0 && uptime >= Duration::from_secs(u64::from(idle_minutes) * 60)
}

fn validated_executable(path: &Path) -> Result<PathBuf, String> {
    // Legacy/manual UI may supply a full path, but no current-directory or
    // PATH search is allowed. This does not authenticate a user-picked binary.
    if !path.is_absolute() || !is_vendor_name(path) {
        return Err("Select the full path to the installed V-Ray Standalone executable.".into());
    }
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err("The selected V-Ray executable was not found.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0) {
            return Err("The selected V-Ray binary isn't executable.".into());
        }
    }
    Ok(path.to_owned())
}

fn server_command(executable: &Path, port: u16, idle_close_minutes: u16) -> Command {
    // Official Chaos Standalone docs: -server, -portNumber=N. Match the
    // C4D/DR2 installation and RayOps; no GUI or dispatcher arguments.
    let mut command = Command::new(executable);
    command
        .arg("-server")
        .arg(format!("-portNumber={port}"))
        .env_remove("VRAY_CMD_PREFIX")
        .env_remove("VRAY_CMD_SUFFIX")
        .env_remove("VRAY_CMD_PREFIX_x64")
        .env_remove("VRAY_CMD_SUFFIX_x64")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if idle_close_minutes > 0 {
        command.arg(format!("-autoCloseIfIdle={idle_close_minutes}"));
    }
    if let Some(parent) = executable.parent() {
        command.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn attach_log_reader<R: Read + Send + 'static>(
    mut stream: R,
    prefix: &'static str,
    logs: Arc<Mutex<LogRing>>,
    run_id: u64,
) -> io::Result<()> {
    thread::Builder::new()
        .name("raykit-server-log".into())
        .spawn(move || {
            let mut in_buffer = [0_u8; 4096];
            let mut line = Vec::with_capacity(LOG_LINE_BYTES);
            let mut truncated = false;
            let flush = |line: &mut Vec<u8>, truncated: &mut bool| {
                if !line.is_empty() {
                    let displayed = String::from_utf8_lossy(line);
                    let cleaned: String = displayed
                        .chars()
                        .filter(|c| !c.is_control() || *c == '\t')
                        .collect();
                    let cleaned = cleaned.trim_end();
                    if !cleaned.is_empty() {
                        let mut logs = logs.lock().unwrap_or_else(|error| error.into_inner());
                        if logs.current_run == run_id {
                            if !*truncated && let Some(activity) = reported_activity(cleaned) {
                                logs.activity = Some((activity, Instant::now()));
                            }
                            logs.push(format!(
                                "{prefix}{cleaned}{}",
                                if *truncated { "…" } else { "" }
                            ));
                        }
                    }
                }
                line.clear();
                *truncated = false;
            };
            loop {
                match stream.read(&mut in_buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        for &byte in &in_buffer[..n] {
                            if matches!(byte, b'\n' | b'\r') {
                                flush(&mut line, &mut truncated);
                            } else if line.len() < LOG_LINE_BYTES {
                                line.push(byte);
                            } else {
                                truncated = true;
                            }
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            flush(&mut line, &mut truncated);
        })
        .map(|_| ())
}

#[derive(Debug, Eq, PartialEq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
enum Listener {
    Owned,
    Other(u32),
    Absent,
    Unknown,
}

#[cfg(not(windows))]
fn observe_listener(_port: u16, _owner_pid: Option<u32>) -> Listener {
    Listener::Unknown
}

#[cfg(windows)]
fn observe_listener(port: u16, owner_pid: Option<u32>) -> Listener {
    windows_tcp::observe(port, owner_pid)
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
enum AddressFamily {
    V4,
    V6,
}

/// Microsoft MIB_TCPTABLE_OWNER_PID and MIB_TCP6TABLE_OWNER_PID contain a
/// 4-byte entry count followed by 4-byte-aligned rows. IPv6 addresses are
/// each 16 bytes; all other fields are single DWORDs. Parse only port, state,
/// and PID and never touch addresses or establish a connection.
#[cfg(any(windows, test))]
fn scan_listeners(
    words: &[u32],
    family: AddressFamily,
    port: u16,
    owner_pid: Option<u32>,
) -> Option<Listener> {
    let (&count, data) = words.split_first()?;
    let (row_words, port_index, state_index, pid_index) = match family {
        AddressFamily::V4 => (6_usize, 2, 0, 5),
        AddressFamily::V6 => (14_usize, 5, 12, 13),
    };
    let required = (count as usize).checked_mul(row_words)?;
    let mut other = None;
    for row in data.get(..required)?.chunks_exact(row_words) {
        let on_port = u16::from_be(row[port_index] as u16) == port;
        if !on_port || row[state_index] != 2 {
            continue;
        }
        let pid = row[pid_index];
        if owner_pid == Some(pid) {
            return Some(Listener::Owned);
        }
        other = Some(pid);
    }
    Some(other.map_or(Listener::Absent, Listener::Other))
}

#[cfg(windows)]
mod windows_tcp {
    use super::{AddressFamily, Listener, scan_listeners};
    use std::{ffi::c_void, ptr};

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
    const NO_ERROR: u32 = 0;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const MAX_BYTES: u32 = 16 * 1024 * 1024;

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut c_void,
            size: *mut u32,
            order: i32,
            family: u32,
            table_class: u32,
            reserved: u32,
        ) -> u32;
    }

    pub(super) fn observe(port: u16, owner_pid: Option<u32>) -> Listener {
        let mut failed = false;
        let mut other = None;
        for (family, number) in [(AddressFamily::V4, AF_INET), (AddressFamily::V6, AF_INET6)] {
            let observed =
                table(number).and_then(|words| scan_listeners(&words, family, port, owner_pid));
            match observed {
                Some(Listener::Owned) => return Listener::Owned,
                Some(Listener::Other(pid)) => other = Some(pid),
                Some(Listener::Absent) => {}
                Some(Listener::Unknown) | None => failed = true,
            }
        }
        if let Some(pid) = other {
            Listener::Other(pid)
        } else if failed {
            Listener::Unknown
        } else {
            Listener::Absent
        }
    }

    fn table(family: u32) -> Option<Vec<u32>> {
        let mut bytes = 0;
        // SAFETY: a null table pointer with a writable size is the documented
        // initial size query. Reserved is zero and the family/class are valid.
        let result = unsafe {
            GetExtendedTcpTable(
                ptr::null_mut(),
                &mut bytes,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if result != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        for _ in 0..3 {
            if !(4..=MAX_BYTES).contains(&bytes) {
                return None;
            }
            let mut words = vec![0_u32; (bytes as usize).div_ceil(4)];
            let mut written = bytes;
            // SAFETY: words is DWORD-aligned and has at least bytes allocated;
            // written supplies that capacity and receives the output length.
            let result = unsafe {
                GetExtendedTcpTable(
                    words.as_mut_ptr().cast(),
                    &mut written,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match result {
                NO_ERROR if (4..=bytes).contains(&written) => {
                    words.truncate(written as usize / 4);
                    return Some(words);
                }
                ERROR_INSUFFICIENT_BUFFER => bytes = written,
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_activity_uses_only_explicit_owned_node_lines() {
        use ServerActivity::*;
        let report = |body| reported_activity(&format!("[2026/Nov/30|00:00:36] [230 MB] {body}"));
        for (line, activity) in [
            ("Running as render server node - waiting for requests on port 59103. Press Ctrl+C to exit.", Some(Waiting)),
            ("Receiving DR textured fixture.vrscene 1KB", Some(ReceivingScene)),
            ("Preparing renderer...", Some(PreparingScene)),
            ("Starting frame 0.", Some(FrameStarted)),
            ("  Camera rays: 29400 (1.53 per pixel)", Some(RaysReported)),
            ("  Camera rays: 0 (0.00 per pixel)", None),
            ("Receiving assets 4MB", None),
            ("Connected to render server 127.0.0.1:59103", None),
            ("GPU memory: 206 MB", None),
            ("warning: Starting frame 0.", None),
        ] {
            assert_eq!(report(line), activity, "{line}");
        }
        assert_eq!(reported_activity("Starting frame 0."), None);
    }

    #[test]
    fn vendor_command_uses_one_target_port_and_disables_ambient_cli_overrides() {
        let command = server_command(
            Path::new(if cfg!(windows) {
                "C:/tools/vray.exe"
            } else {
                "/tools/vray"
            }),
            DEFAULT_PORT,
            0,
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-server", "-portNumber=20209"]
        );
        for key in [
            "VRAY_CMD_PREFIX",
            "VRAY_CMD_SUFFIX",
            "VRAY_CMD_PREFIX_x64",
            "VRAY_CMD_SUFFIX_x64",
        ] {
            assert!(
                command
                    .get_envs()
                    .any(|(name, value)| name == key && value.is_none())
            );
        }
    }

    #[test]
    fn idle_timeout_is_sent_as_minutes_only_when_requested() {
        let command = server_command(Path::new("vray"), 20341, 17);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-server", "-portNumber=20341", "-autoCloseIfIdle=17"]
        );
    }

    #[test]
    fn early_or_unsuccessful_exits_do_not_count_as_idle_shutdown() {
        let minute = Duration::from_secs(60);
        assert!(clean_exit_after_idle_interval(true, minute, 1));
        assert!(!clean_exit_after_idle_interval(
            true,
            minute - Duration::from_millis(1),
            1
        ));
        assert!(!clean_exit_after_idle_interval(false, minute, 1));
        assert!(!clean_exit_after_idle_interval(true, minute, 0));
    }

    #[test]
    fn ipv4_parser_does_not_adopt_foreign_process_or_treat_established_as_listener() {
        let port_word = u32::from(DEFAULT_PORT.to_be());
        let words = [
            3, 5, 0, port_word, 0, 0, 65, // ESTABLISHED, never ready
            2, 0, 7, 0, 0, 65, // different port, never ready
            2, 0, port_word, 0, 0, 66, // a different owner on chosen port
        ];
        assert_eq!(
            scan_listeners(&words, AddressFamily::V4, DEFAULT_PORT, Some(65)),
            Some(Listener::Other(66))
        );
        assert_eq!(
            scan_listeners(&words, AddressFamily::V4, DEFAULT_PORT, Some(66)),
            Some(Listener::Owned)
        );
        assert_eq!(
            scan_listeners(&words, AddressFamily::V4, DEFAULT_PORT + 1, Some(66)),
            Some(Listener::Absent)
        );
    }

    #[test]
    fn ipv6_parser_checks_state_port_pid_and_never_reads_a_truncated_table() {
        let mut words = [0; 15];
        words[0] = 1;
        words[1 + 5] = u32::from(65_535_u16.to_be());
        words[1 + 12] = 2;
        words[1 + 13] = 24;
        assert_eq!(
            scan_listeners(&words, AddressFamily::V6, 65_535, Some(24)),
            Some(Listener::Owned)
        );
        assert_eq!(
            scan_listeners(&words[..14], AddressFamily::V6, 65_535, Some(24)),
            None
        );
    }

    #[test]
    fn rejects_zero_or_wrong_executable_without_starting_anything() {
        let controller = ServerController::new();
        assert!(
            controller
                .start(ServerConfig {
                    executable: "untrusted-script".into(),
                    port: DEFAULT_PORT,
                    auto_restart: true,
                    idle_close_minutes: 0,
                    assets_cache: None,
                })
                .is_err()
        );
        assert!(
            controller
                .start(ServerConfig {
                    executable: "vray.exe".into(),
                    port: 0,
                    auto_restart: true,
                    idle_close_minutes: 0,
                    assets_cache: None,
                })
                .is_err()
        );
        assert_eq!(controller.snapshot().phase, ServerPhase::Stopped);
    }

    #[test]
    fn rejects_timeout_above_ui_limit_before_launch() {
        let controller = ServerController::new();
        let error = controller
            .start(ServerConfig {
                executable: PathBuf::from(if cfg!(windows) { "vray.exe" } else { "vray" }),
                port: DEFAULT_PORT,
                auto_restart: true,
                idle_close_minutes: MAX_IDLE_CLOSE_MINUTES + 1,
                assets_cache: None,
            })
            .unwrap_err();
        assert!(error.contains("idle timeout"));
        assert_eq!(controller.snapshot().phase, ServerPhase::Stopped);
    }

    #[test]
    fn rolling_log_cap_keeps_latest_line_and_tracks_revision() {
        let mut logs = LogRing::default();
        for index in 0..(LOG_LINES + 30) {
            logs.push(index.to_string());
        }
        assert_eq!(logs.lines.len(), LOG_LINES);
        assert_eq!(logs.lines.front().map(String::as_str), Some("30"));
        assert_eq!(logs.revision, (LOG_LINES + 30) as u64);
    }

    #[test]
    fn log_reader_caps_each_line_and_ignores_a_prior_run() {
        let logs = Arc::new(Mutex::new(LogRing {
            current_run: 42,
            ..LogRing::default()
        }));
        let bytes = format!("{}\rlatest\n", "x".repeat(LOG_LINE_BYTES * 3));
        attach_log_reader(io::Cursor::new(bytes), "", Arc::clone(&logs), 42).unwrap();
        attach_log_reader(
            io::Cursor::new(b"late old run\n"),
            "",
            Arc::clone(&logs),
            41,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while logs.lock().unwrap().revision < 2 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let logs = logs.lock().unwrap();
        assert_eq!(logs.lines.len(), 2);
        assert_eq!(logs.lines[0].as_bytes().len(), LOG_LINE_BYTES + "…".len());
        assert_eq!(logs.lines[1], "latest");
    }

    #[cfg(windows)]
    #[test]
    fn real_windows_tcp_table_reports_synthetic_loopback_owner() {
        // Disposable ephemeral Windows listener; no V-Ray or outbound traffic.
        let socket = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let own_pid = std::process::id();
        assert_eq!(observe_listener(port, Some(own_pid)), Listener::Owned);
        assert_eq!(
            observe_listener(port, Some(own_pid.wrapping_add(1))),
            Listener::Other(own_pid)
        );
    }


    #[cfg(windows)]
    #[test]
    #[ignore = "requires installed V-Ray; set RAYKIT_CHAOS_TOOLS. Opens a disposable local listener without changing firewall or router settings."]
    fn windows_chaos_owned_render_server_lifecycle() {
        use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

        let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
        let executable = crate::core::discover(crate::core::Tool::Render, Some(&root)).unwrap();
        let cache = PathBuf::from(std::env::var_os("RAYKIT_SERVER_TEST_CACHE").unwrap());
        assert!(cache.is_absolute() && cache.is_dir());
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let config = ServerConfig {
            executable, port, auto_restart: false, idle_close_minutes: 0,
            assets_cache: Some(cache.clone()),
        };
        let controller = ServerController::new();
        let wait = |want: ServerPhase, different_from: Option<u32>| {
            let deadline = Instant::now() + Duration::from_secs(18);
            loop {
                let value = controller.snapshot();
                if value.phase == want && different_from.is_none_or(|pid| value.pid != Some(pid)) {
                    break value;
                }
                assert!(Instant::now() < deadline, "wanted {want:?}, got {value:?}: {:?}", controller.recent_logs());
                thread::sleep(Duration::from_millis(50));
            }
        };
        controller.start(config.clone()).unwrap();
        let refused = wait(ServerPhase::Failed, None);
        assert!(refused.pid.is_none());
        assert!(refused.message.unwrap().contains("already in use"));
        assert_eq!(observe_listener(port, Some(std::process::id())), Listener::Owned);
        drop(held);

        controller.start(config).unwrap();
        let first = wait(ServerPhase::Listening, None).pid.unwrap();
        assert_eq!(observe_listener(port, Some(first)), Listener::Owned);
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).unwrap();
        let metadata = cache.join(format!("dr2_cache_{port}.txt"));
        let deadline = Instant::now() + Duration::from_secs(4);
        while !metadata.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(30));
        }
        assert!(metadata.is_file(), "vendor cache was not in the isolated folder: {:?}", controller.recent_logs());

        controller.restart().unwrap();
        let second = wait(ServerPhase::Listening, Some(first)).pid.unwrap();
        assert_eq!(observe_listener(port, Some(second)), Listener::Owned);
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).unwrap();
        controller.stop().unwrap();
        assert!(wait(ServerPhase::Stopped, None).pid.is_none());
        assert_eq!(observe_listener(port, None), Listener::Absent);
        assert!(TcpStream::connect_timeout(&address, Duration::from_millis(350)).is_err());
        println!("local V-Ray start/restart/stop and occupied port passed; PIDs {first} → {second}");
    }

    #[cfg(unix)]
    mod lifecycle_fixtures {
        use super::*;
        use std::{
            os::unix::fs::PermissionsExt,
            sync::MutexGuard,
            time::{SystemTime, UNIX_EPOCH},
        };

        struct Fixture {
            directory: PathBuf,
            _lock: MutexGuard<'static, ()>,
            controller: ServerController,
        }

        impl Fixture {
            fn new(script: &str) -> Self {
                static SERIAL: Mutex<()> = Mutex::new(());
                let lock = SERIAL.lock().unwrap_or_else(|error| error.into_inner());
                let unique = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                let directory = std::env::temp_dir().join(format!(
                    "raykit-server-fixture-{}-{unique}",
                    std::process::id()
                ));
                fs::create_dir(&directory).unwrap();
                let executable = directory.join("vray");
                fs::write(&executable, format!("#!/bin/sh\nset -eu\ntest \"$1\" = -server\ntest \"$2\" = -portNumber=20209\n{script}\n")).unwrap();
                fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
                Self {
                    directory,
                    _lock: lock,
                    controller: ServerController::new(),
                }
            }

            fn config(&self, auto_restart: bool) -> ServerConfig {
                ServerConfig {
                    executable: self.directory.join("vray"),
                    port: DEFAULT_PORT,
                    auto_restart,
                    idle_close_minutes: 0,
                    assets_cache: None,
                }
            }

            fn wait(&self, condition: impl Fn(&ServerSnapshot) -> bool) -> ServerSnapshot {
                let until = Instant::now() + Duration::from_secs(7);
                loop {
                    let snapshot = self.controller.snapshot();
                    if condition(&snapshot) {
                        return snapshot;
                    }
                    assert!(
                        Instant::now() < until,
                        "condition timed out: {snapshot:?}; log {:?}",
                        self.controller.recent_logs()
                    );
                    thread::sleep(Duration::from_millis(15));
                }
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.directory);
            }
        }

        #[test]
        fn start_restart_and_stop_replace_only_the_direct_owned_child() {
            let fixture =
                Fixture::new("printf 'Pretending to listen on TCP\\n'; exec /bin/sleep 60");
            let now = Instant::now();
            let unrelated_child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
            let mut unrelated = Running {
                sampler: RenderSampler::new(unrelated_child.id()),
                child: unrelated_child,
                started: now,
                next_listener_check: now,
                after_exit: None,
                poll_failed: false,
            };
            fixture.controller.start(fixture.config(false)).unwrap();
            let first = fixture.wait(|s| s.phase == ServerPhase::Running);
            assert!(first.pid.is_some());
            // Linux fixture emits a misleading string; no owner table means no
            // verified readiness. Never infer Listening from stdout.
            assert_ne!(first.phase, ServerPhase::Listening);
            fixture.controller.restart().unwrap();
            let later = fixture.wait(|s| s.phase == ServerPhase::Running && s.pid != first.pid);
            assert!(later.pid.is_some());
            fixture.controller.stop().unwrap();
            let stopped = fixture.wait(|s| s.phase == ServerPhase::Stopped);
            assert_eq!(stopped.pid, None);
            assert!(unrelated.child.try_wait().unwrap().is_none());
            assert!(fixture.controller.log_revision() >= 6);
            assert!(
                fixture
                    .controller
                    .recent_logs()
                    .iter()
                    .any(|line| line.contains("Stopping owned"))
            );
        }

        #[test]
        fn manual_stop_cancels_pending_auto_restart() {
            let fixture = Fixture::new("printf 'fatal fake error\\n' >&2; exit 7");
            fixture.controller.start(fixture.config(true)).unwrap();
            fixture.wait(|s| s.phase == ServerPhase::RestartWait);
            fixture.controller.stop().unwrap();
            fixture.wait(|s| s.phase == ServerPhase::Stopped);
            thread::sleep(RESTART_DELAY + Duration::from_millis(150));
            assert_eq!(fixture.controller.snapshot().phase, ServerPhase::Stopped);
            let logs = fixture.controller.recent_logs();
            assert_eq!(
                logs.iter()
                    .filter(|line| line.starts_with("Owned V-Ray process started"))
                    .count(),
                1
            );
            assert!(
                logs.iter()
                    .any(|line| line.contains("Cancelled the scheduled"))
            );
        }

        #[test]
        fn unexpected_exit_restarts_only_when_opted_in_after_three_seconds() {
            let fixture = Fixture::new(
                "if test -e already-started; then exec /bin/sleep 60; fi; : > already-started; exit 9",
            );
            fixture
                .controller
                .start(ServerConfig {
                    idle_close_minutes: 1,
                    assets_cache: None,
                    ..fixture.config(true)
                })
                .unwrap();
            fixture.wait(|s| s.phase == ServerPhase::RestartWait);
            let since = Instant::now();
            let second = fixture.wait(|s| s.phase == ServerPhase::Running);
            assert!(second.pid.is_some());
            assert!(since.elapsed() >= RESTART_DELAY - Duration::from_millis(70));
            fixture.controller.stop().unwrap();
            fixture.wait(|s| s.phase == ServerPhase::Stopped);
        }

        #[test]
        fn eligible_clean_exit_does_not_reschedule_an_opted_in_server() {
            let fixture = Fixture::new("test \"$3\" = -autoCloseIfIdle=1; exit 0");
            let snapshot = Arc::new(Mutex::new(ServerSnapshot::default()));
            let logs = Arc::new(Mutex::new(LogRing::default()));
            let mut worker = Worker::new(Arc::clone(&snapshot), logs, Arc::new(Mutex::new(None)));
            worker.config = Some(ServerConfig {
                idle_close_minutes: 1,
                assets_cache: None,
                ..fixture.config(true)
            });
            worker.launch();
            let process = worker.running.as_mut().unwrap();
            let status = process.child.wait().unwrap();
            let after_idle = process.started + Duration::from_secs(61);
            assert!(status.success());
            worker.on_exit(status, after_idle);
            assert!(worker.auto_restart_at.is_none());
            assert!(worker.running.is_none());
            let snapshot = snapshot.lock().unwrap();
            assert_eq!(snapshot.phase, ServerPhase::Stopped);
            assert_eq!(snapshot.message.as_deref(), Some(NORMAL_IDLE_EXIT_MESSAGE));
        }

        #[test]
        fn without_opt_in_an_exit_is_a_failure_not_an_automatic_restart() {
            let fixture = Fixture::new("exit 19");
            fixture.controller.start(fixture.config(false)).unwrap();
            let stopped = fixture.wait(|s| s.phase == ServerPhase::Failed);
            assert_eq!(stopped.pid, None);
            assert!(
                stopped
                    .message
                    .is_some_and(|text| text.contains("unexpectedly"))
            );
        }
    }
}
