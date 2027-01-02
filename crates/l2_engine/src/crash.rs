//! Reports about crashes, so that players can tell what went wrong.
//!
//! [`run`](crate::run) takes care of this. When the game panics or ends with an error, it
//! writes a text file to `crashes` in the directory of the
//! [player's files](crate::files::GameFiles::user). It says what happened and where, which
//! functions were running, what computer it was, and what was logged before. A game that
//! was killed, for example by a fault in a driver, cannot write anything anymore. It leaves
//! a file behind that becomes a report when the game starts again.
//!
//! Nothing is sent anywhere. A game that was given to players shows a message when it
//! crashes, and can show [the reports that nobody has seen yet](unseen) the next time, to
//! ask the player to pass them on. The name of the player's home directory is left out.
//!
//! The reports only contain log messages if the logger is installed with
//! [`record`]. [`note`] adds other things that are worth knowing, such as the name of the
//! level.

use std::{
    backtrace::Backtrace,
    collections::VecDeque,
    env,
    error::Error,
    fmt::Write as _,
    fs::{self, File},
    io::{self, Seek, Write},
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    sync::{Mutex, MutexGuard, Once, PoisonError, TryLockError},
    thread::{self, ThreadId},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use log::{LevelFilter, Log, Metadata, Record, SetLoggerError};

use crate::files::GameFiles;

/// How many log messages a report contains.
const MESSAGES: usize = 100;
/// How many reports are kept.
const KEPT: usize = 10;
/// One problem often leads to others, which are not interesting.
const MOST_PER_RUN: u32 = 3;
/// Marks reports that the player has not seen.
const UNSEEN: &str = ".new.txt";

static STATE: Mutex<State> = Mutex::new(State {
    messages: VecDeque::new(),
    notes: Vec::new(),
    watch: None,
});

struct State {
    messages: VecDeque<String>,
    notes: Vec<(String, String)>,
    watch: Option<Watch>,
}

/// A running game.
struct Watch {
    game: String,
    directory: PathBuf,
    installed: bool,
    started: Instant,
    thread: ThreadId,
    /// Private, and pointless for whoever reads the report.
    home: Option<String>,
    /// Is a report if the game does not get to delete it.
    trace: Option<Trace>,
    reports: u32,
}

/// Locked for as long as the program runs.
struct Trace {
    file: File,
    path: PathBuf,
    size: usize,
}

/// A crash that has been written down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub path: PathBuf,
    pub text: String,
}

impl Report {
    /// In one line, what went wrong.
    pub fn problem(&self) -> &str {
        let mut lines = self.text.lines();
        let line = lines.find_map(|line| line.strip_prefix("Problem: "));
        line.unwrap_or("unknown")
    }

    /// Keeps the file, but [`unseen`] will not return it again.
    pub fn dismiss(&self) -> io::Result<()> {
        let name = self.path.to_string_lossy();
        match name.strip_suffix(UNSEEN) {
            Some(name) => fs::rename(&self.path, format!("{name}.txt")),
            None => Ok(()),
        }
    }
}

/// The reports that were not [dismissed](Report::dismiss) yet, starting with the latest.
pub fn unseen(files: &GameFiles) -> Vec<Report> {
    let mut paths = files_ending_with(&directory(files), UNSEEN);
    paths.reverse();
    let reports = paths.into_iter().filter_map(|path| {
        let text = fs::read_to_string(&path).ok()?;
        Some(Report { path, text })
    });
    reports.collect()
}

/// Remembers a fact for the report, in place of an earlier one with the same name.
pub fn note(name: &str, value: impl Into<String>) {
    let mut state = lock();
    let value = value.into();
    match state.notes.iter_mut().find(|(known, _)| known == name) {
        Some((_, known)) if *known == value => return,
        Some((_, known)) => *known = value,
        None => state.notes.push((name.to_owned(), value)),
    }
    state.write_trace();
}

/// Makes a logger the one of the program, and remembers its latest messages for reports.
///
/// ```no_run
/// # struct MyLogger;
/// # impl log::Log for MyLogger {
/// #     fn enabled(&self, _: &log::Metadata) -> bool { true }
/// #     fn log(&self, _: &log::Record) {}
/// #     fn flush(&self) {}
/// # }
/// l2_engine::crash::record(MyLogger, log::LevelFilter::Info).unwrap();
/// ```
pub fn record(logger: impl Log + 'static, level: LevelFilter) -> Result<(), SetLoggerError> {
    log::set_boxed_logger(Box::new(Recorder(logger)))?;
    log::set_max_level(level);
    Ok(())
}

struct Recorder<L>(L);

impl<L: Log> Log for Recorder<L> {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.0.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let (level, place) = (record.level(), record.target());
            // Must not happen while the state is locked, because it can panic.
            let message = format!("{level:5} {place}: {}", record.args());
            lock().add_message(message);
        }
        self.0.log(record);
    }

    fn flush(&self) {
        self.0.flush();
    }
}

/// Starts to write reports for a game.
pub(crate) fn watch(files: &GameFiles, title: &str, version: &str) {
    let watch = Watch::new(files, format!("{title} {version}").trim());
    let mut state = lock();
    state.watch = Some(watch);
    state.write_trace();
    drop(state);

    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = panic::take_hook();
        panic::set_hook(Box::new(move |panic| {
            report_panic(panic);
            usual(panic);
        }));
    });
}

/// The game has ended without a problem.
pub(crate) fn finish() {
    let mut state = lock();
    if let Some(watch) = &mut state.watch {
        watch.remove_trace();
    }
    state.watch = None;
}

/// Writes a report because the game cannot go on.
pub(crate) fn report_error(error: &dyn Error) {
    let mut problem = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        // Many errors already mention what has caused them.
        let text = error.to_string();
        if !problem.contains(&text) {
            let _ = write!(problem, ": {text}");
        }
        source = error.source();
    }
    let mut state = lock();
    let report = state.report(&problem, None, None, true);
    drop(state);
    announce(report, true);
}

fn report_panic(panic: &PanicHookInfo) {
    // The panic may have happened while this thread was logging something.
    let Some(mut state) = try_lock(Duration::from_millis(200)) else {
        return;
    };
    let Some(watch) = &state.watch else {
        return;
    };
    // The game may go on without other threads.
    let ends = thread::current().id() == watch.thread;
    let message = panic.payload_as_str().unwrap_or("unknown");
    let thread = thread::current();
    // The main thread has no name if another program has loaded the game.
    let usual = if ends { "main" } else { "without a name" };
    let thread = thread.name().unwrap_or(usual).to_owned();
    let place = match panic.location() {
        Some(place) => format!("{place}, in the thread `{thread}`"),
        None => format!("in the thread `{thread}`"),
    };
    let calls = Backtrace::force_capture().to_string();
    let report = state.report(message, Some(&place), Some(&shorten(&calls)), ends);
    drop(state);
    announce(report, ends);
}

/// Tells the developer or the player where the report is.
fn announce(report: Option<(PathBuf, String, bool)>, ends: bool) {
    let Some((path, game, installed)) = report else {
        return;
    };
    log::error!("wrote a report about this to {}", path.display());
    // The tests crash on purpose, which nobody has to be told.
    if ends && installed && !cfg!(test) {
        show_message(&format!(
            "{game} has stopped because of a problem. Sorry about that!\n\nThere is a report \
             about it that can help to solve the problem:\n{}\n\nIt was not sent to anyone.",
            path.display()
        ));
    }
}

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn try_lock(patience: Duration) -> Option<MutexGuard<'static, State>> {
    let start = Instant::now();
    loop {
        match STATE.try_lock() {
            Ok(state) => return Some(state),
            Err(TryLockError::Poisoned(state)) => return Some(state.into_inner()),
            Err(TryLockError::WouldBlock) if start.elapsed() > patience => return None,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1)),
        }
    }
}

impl State {
    fn add_message(&mut self, message: String) {
        /// In bytes. When it is larger, only the latest messages are kept.
        const LARGEST: usize = 200_000;
        let time = self.watch.as_ref().map(|watch| watch.started.elapsed());
        let time = time.unwrap_or_default().as_secs_f32();
        let line = format!("{time:8.2} {message}\n");
        if self.messages.len() == MESSAGES {
            self.messages.pop_front();
        }
        let home = self.watch.as_ref().and_then(|watch| watch.home.clone());
        let shown = without_home(&line, home.as_deref());
        self.messages.push_back(line);
        let trace = self.watch.as_mut().and_then(|watch| watch.trace.as_mut());
        if let Some(trace) = trace {
            trace.size += shown.len();
            if trace.size > LARGEST {
                self.write_trace();
            } else {
                // If this does not work, logging another problem would not help.
                let _ = trace.file.write_all(shown.as_bytes());
            }
        }
    }

    /// Brings what will be left of the game up to date, in case it is killed.
    fn write_trace(&mut self) {
        let problem = "the game ended without closing, for example because it was killed";
        let Some(text) = self.text(problem, None, None) else {
            return;
        };
        let trace = self.watch.as_mut().and_then(|watch| watch.trace.as_mut());
        if let Some(trace) = trace {
            trace.size = text.len();
            let _ = trace.file.set_len(0);
            let _ = trace.file.rewind();
            let _ = trace.file.write_all(text.as_bytes());
        }
    }

    /// Unless the game goes on, it `ends`. Returns the file, the name of the game, and whether a player is using it.
    fn report(
        &mut self,
        problem: &str,
        place: Option<&str>,
        calls: Option<&str>,
        ends: bool,
    ) -> Option<(PathBuf, String, bool)> {
        let text = self.text(problem, place, calls)?;
        let watch = self.watch.as_mut()?;
        watch.reports += 1;
        if watch.reports > MOST_PER_RUN {
            return None;
        }
        if ends {
            watch.remove_trace();
        }
        let path = write_report(&watch.directory, SystemTime::now(), &text).ok()?;
        Some((path, watch.game.clone(), watch.installed))
    }

    fn text(&self, problem: &str, place: Option<&str>, calls: Option<&str>) -> Option<String> {
        let watch = self.watch.as_ref()?;
        let ran = watch.started.elapsed();
        let start = SystemTime::now() - ran;
        let mut text = format!(
            "{} crashed\n\nProblem: {}\n",
            watch.game,
            problem.replace('\n', " ")
        );
        if let Some(place) = place {
            let _ = writeln!(text, "Place: {place}");
        }
        let _ = writeln!(text, "Started: {} UTC", date_and_time(start, ':'));
        if calls.is_some() || place.is_some() {
            let _ = writeln!(text, "Ran for: {} seconds", ran.as_secs());
        }
        let _ = writeln!(text, "System: {}", system());
        for (name, value) in &self.notes {
            let _ = writeln!(text, "{name}: {}", value.replace('\n', " "));
        }
        if let Some(calls) = calls {
            let _ = write!(text, "\nFunctions, from the innermost:\n{calls}");
        }
        text += "\nLatest messages, with the seconds since the start:\n";
        self.messages.iter().for_each(|line| text += line);
        Some(without_home(&text, watch.home.as_deref()))
    }
}

impl Watch {
    fn new(files: &GameFiles, game: &str) -> Self {
        let directory = directory(files);
        // A developer often ends the game from the outside, and sees when it crashes.
        collect_traces(&directory, files.is_installed());
        let trace = Trace::new(&directory);
        if let Err(error) = &trace {
            log::warn!("could not write to {}: {error}", directory.display());
        }
        let home = env::home_dir().map(|home| home.to_string_lossy().into_owned());
        Self {
            game: game.to_owned(),
            directory,
            installed: files.is_installed(),
            started: Instant::now(),
            thread: thread::current().id(),
            home: home.filter(|home| home.len() > 1),
            trace: trace.ok(),
            reports: 0,
        }
    }

    fn remove_trace(&mut self) {
        if let Some(Trace { file, path, .. }) = self.trace.take() {
            // Windows does not delete open files.
            drop(file);
            let _ = fs::remove_file(path);
        }
    }
}

impl Trace {
    fn new(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let path = directory.join(format!("running_{}.trace", process::id()));
        let file = File::create(&path)?;
        file.try_lock()?;
        Ok(Self {
            file,
            path,
            size: 0,
        })
    }
}

fn directory(files: &GameFiles) -> PathBuf {
    files.user("crashes")
}

/// Turns what killed games have left into reports, or only deletes it.
fn collect_traces(directory: &Path, keep: bool) {
    for path in files_ending_with(directory, ".trace") {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        // Several games can run at the same time.
        if file.try_lock().is_err() {
            continue;
        }
        let time = file.metadata().and_then(|metadata| metadata.modified());
        drop(file);
        if keep && let Ok(text) = fs::read_to_string(&path) {
            let time = time.unwrap_or_else(|_| SystemTime::now());
            if let Err(error) = write_report(directory, time, &text) {
                log::warn!("could not write a crash report: {error}");
            }
        }
        let _ = fs::remove_file(path);
    }
}

fn write_report(directory: &Path, time: SystemTime, text: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let name = date_and_time(time, '-').replace(' ', "_");
    // There can be several in a second.
    let names = (1..).map(|i| match i {
        1 => name.clone(),
        _ => format!("{name}_{i}"),
    });
    let mut free = names.filter(|name| {
        let taken = |end: &str| directory.join(format!("{name}{end}")).exists();
        !taken(UNSEEN) && !taken(".txt")
    });
    let name = free.next().unwrap_or(name);
    let path = directory.join(name + UNSEEN);
    fs::write(&path, text)?;
    let all = files_ending_with(directory, ".txt");
    for old in &all[..all.len().saturating_sub(KEPT)] {
        let _ = fs::remove_file(old);
    }
    Ok(path)
}

/// In the order of their names, so the latest report is the last one.
fn files_ending_with(directory: &Path, end: &str) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    let mut paths: Vec<_> = paths
        .filter(|path| path.to_string_lossy().ends_with(end))
        .collect();
    paths.sort();
    paths
}

fn without_home(text: &str, home: Option<&str>) -> String {
    match home {
        Some(home) => text.replace(home, "~"),
        None => text.to_owned(),
    }
}

/// The part of a backtrace that belongs to the game: without what handles the panic, and
/// what starts the program.
fn shorten(calls: &str) -> String {
    const MOST: usize = 80;
    let mut frames: Vec<String> = Vec::new();
    for line in calls.lines() {
        // Each function has a number. The next line may say where it is.
        let number = line.trim_start().split(':').next().unwrap_or("");
        let is_new = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
        match frames.last_mut() {
            Some(frame) if !is_new => *frame += &format!("{line}\n"),
            _ => frames.push(format!("{line}\n")),
        }
    }
    let start = frames.iter().rposition(|frame| {
        frame.contains("core::panicking::") || frame.contains("std::panicking::begin_panic")
    });
    let rest = &frames[start.map_or(0, |start| start + 1)..];
    let end = rest
        .iter()
        .position(|frame| frame.contains("__rust_begin_short_backtrace"));
    rest[..end.unwrap_or(rest.len()).min(MOST)].concat()
}

fn system() -> String {
    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let name = if cfg!(target_os = "linux") {
        let about = read("/etc/os-release");
        let mut lines = about.lines();
        let name = lines.find_map(|line| line.strip_prefix("PRETTY_NAME="));
        let name = name.unwrap_or("Linux").trim_matches('"').to_owned();
        format!(
            "{name}, kernel {}",
            read("/proc/sys/kernel/osrelease").trim()
        )
    } else {
        env::consts::OS.to_owned()
    };
    let threads = thread::available_parallelism().map_or(0, |count| count.get());
    format!("{name}, {}, {threads} processor threads", env::consts::ARCH)
}

/// For example `2026-12-31 15:30:12`, in universal time.
fn date_and_time(time: SystemTime, separator: char) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (days, seconds) = (seconds / 86400, seconds % 86400);
    // Years that begin in March have the leap day at their end. This starts in the year 0,
    // and 400 years always have the same number of days.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (year, month) = match month {
        0..10 => (year, month + 3),
        _ => (year + 1, month - 9),
    };
    let year = era * 400 + year;
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let s = separator;
    format!("{year}-{month:02}-{day:02} {hour:02}{s}{minute:02}{s}{second:02}")
}

/// Opens a small window that stays when the game is gone. Uses programs that the system
/// already has, because the game may not even be able to open a window.
fn show_message(text: &str) {
    let commands: Vec<Command> = if cfg!(windows) {
        let mut command = Command::new("powershell");
        // The text is not a part of the script, so it cannot do anything.
        let script = "Add-Type -AssemblyName System.Windows.Forms; \
                      [System.Windows.Forms.MessageBox]::Show($env:L2_MESSAGE)";
        command.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script]);
        command.env("L2_MESSAGE", text);
        vec![command]
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("osascript");
        let script = "on run arguments\ndisplay alert (item 1 of arguments)\nend run";
        command.args(["-e", script, text]);
        vec![command]
    } else {
        let mut kde = Command::new("kdialog");
        kde.args(["--error", text]);
        let mut gnome = Command::new("zenity");
        gnome.args(["--error", "--no-markup", "--text", text]);
        let mut old = Command::new("xmessage");
        old.arg(text);
        let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        match desktop.contains("KDE") {
            true => vec![kde, gnome, old],
            false => vec![gnome, kde, old],
        }
    };
    for mut command in commands {
        let command = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if command.spawn().is_ok() {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
