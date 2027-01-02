use super::*;
use crate::test_util::TestDirectory;

fn seconds(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn dates_follow_the_calendar() {
    let date = |time| date_and_time(seconds(time), ':');
    assert_eq!(date(0), "1970-01-01 00:00:00");
    assert_eq!(date(951_782_399), "2000-02-28 23:59:59");
    assert_eq!(date(951_782_400), "2000-02-29 00:00:00");
    assert_eq!(date(1_798_731_012), "2026-12-31 15:30:12");
    assert_eq!(date(1_798_761_600), "2027-01-01 00:00:00");
    assert_eq!(date(4_107_542_400), "2100-03-01 00:00:00");
}

#[test]
fn only_the_latest_reports_are_kept() {
    let directory = TestDirectory::new("crash_reports");
    for i in 0..15 {
        write_report(directory.path(), seconds(i / 2), &i.to_string()).unwrap();
    }
    let paths = files_ending_with(directory.path(), ".txt");
    let texts: Vec<_> = paths
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    let expected: Vec<_> = (5..15).map(|i| i.to_string()).collect();
    assert_eq!(texts, expected);
}

#[test]
fn backtraces_only_show_the_game() {
    let calls = "   0: std::backtrace::Backtrace::create
   1: core::panicking::panic_fmt
             at /rustc/abc/library/core/src/panicking.rs:80:14
   2: game::explode
             at src/main.rs:3:5
   3: game::main
   4: std::panicking::catch_unwind
   5: std::sys::backtrace::__rust_begin_short_backtrace
   6: main
";
    let expected = "   2: game::explode
             at src/main.rs:3:5
   3: game::main
   4: std::panicking::catch_unwind
";
    assert_eq!(shorten(calls), expected);
    assert_eq!(shorten("   0: <unknown>\n"), "   0: <unknown>\n");
}

/// Is run again by the tests below, as a program that ends in different ways.
#[test]
fn a_game_that_crashes() {
    let Ok(directory) = env::var("L2_CRASH_TEST") else {
        return;
    };
    let files = GameFiles::find_from_directory(directory);
    record(Silent, LevelFilter::Info).unwrap();
    log::info!("before the start");
    watch(&files, "Rocket", "1.2");
    note("Level", "moon");
    note("Level", "mars");
    let home = env::home_dir().unwrap();
    log::warn!("could not find {}", home.join("fuel.txt").display());
    match &*env::var("L2_CRASH_END").unwrap() {
        "panic" => panic!("out of\nfuel"),
        "thread" => {
            let thread = thread::Builder::new().name("engine".into());
            let engine = thread.spawn(|| panic!("the engine stopped"));
            assert!(engine.unwrap().join().is_err());
            finish();
        }
        // Nothing is cleaned up, as if someone had killed it.
        "exit" => process::exit(1),
        "error" => {
            let cause = io::Error::other("the hatch is open");
            report_error(&crate::EngineError::Game(cause.into()));
            finish();
        }
        "fine" => finish(),
        _ => unreachable!(),
    }
}

struct Silent;

impl Log for Silent {
    fn enabled(&self, _: &Metadata) -> bool {
        true
    }

    fn log(&self, _: &Record) {}

    fn flush(&self) {}
}

/// Runs the program above. Returns the reports, and how many files there are.
fn play(directory: &TestDirectory, end: &str) -> (Vec<Report>, usize) {
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "crash::tests::a_game_that_crashes"])
        .env("L2_CRASH_TEST", directory.path())
        .env("L2_CRASH_END", end)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.success(), !["panic", "exit"].contains(&end));
    let files = GameFiles::find_from_directory(directory.path());
    let count = fs::read_dir(super::directory(&files)).unwrap().count();
    (unseen(&files), count)
}

#[test]
fn a_panic_leaves_a_report_with_everything_that_is_known() {
    let directory = TestDirectory::new("crash_panic");
    let (reports, count) = play(&directory, "panic");
    assert_eq!((reports.len(), count), (1, 1));
    let report = &reports[0];
    assert_eq!(report.problem(), "out of fuel");
    let expected = [
        "Rocket 1.2 crashed\n",
        "Place: crates/l2_engine/src/crash/tests.rs:",
        "in the thread `crash::tests::a_game_that_crashes`",
        "Level: mars\n",
        "a_game_that_crashes\n",
        "INFO  l2_engine::crash::tests: before the start\n",
        "WARN  l2_engine::crash::tests: could not find ~",
    ];
    // Windows separates directories with another character.
    let text = report.text.replace('\\', "/");
    for expected in expected {
        assert!(text.contains(expected), "{expected} in {text}");
    }
    let home = env::home_dir().unwrap();
    assert!(!report.text.contains(&*home.to_string_lossy()));
    assert!(!report.text.contains("moon"));

    report.dismiss().unwrap();
    assert_eq!(play(&directory, "fine"), (vec![], 1));
}

#[test]
fn a_game_that_was_killed_is_reported_the_next_time() {
    let directory = TestDirectory::new("crash_killed");
    let (reports, count) = play(&directory, "exit");
    assert_eq!((reports.len(), count), (0, 1));
    let (reports, count) = play(&directory, "fine");
    assert_eq!((reports.len(), count), (1, 1));
    assert!(reports[0].problem().contains("without closing"));
    assert!(reports[0].text.contains("Level: mars\n"));
    assert!(reports[0].text.contains("fuel.txt\n"));
}

#[test]
fn errors_and_other_threads_are_reported_too() {
    let directory = TestDirectory::new("crash_errors");
    let (reports, _) = play(&directory, "error");
    assert_eq!(reports[0].problem(), "the hatch is open");
    reports[0].dismiss().unwrap();
    let (reports, _) = play(&directory, "thread");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].problem(), "the engine stopped");
    assert!(reports[0].text.contains("in the thread `engine`"));
}

#[test]
fn games_that_still_run_are_left_alone() {
    let directory = TestDirectory::new("crash_running");
    let trace = Trace::new(directory.path()).unwrap();
    collect_traces(directory.path(), true);
    assert!(trace.path.exists());
    let path = trace.path.clone();
    drop(trace);
    // Processes that other tests start at this moment inherit the lock, for as long as it takes
    // until they run.
    for _ in 0..200 {
        collect_traces(directory.path(), false);
        if !path.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!path.exists());
    assert!(files_ending_with(directory.path(), ".txt").is_empty());
}
