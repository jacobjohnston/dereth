//! Not ACE: the capped, buffered log file: lines reach the file in order on flush, close and drop,
//! the writer flushes on its own within a second, and a file past its cap is trimmed to its newest
//! whole lines under one name.
//! Fixture: files in a scratch folder under the target directory.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use empyrean_common::log_file::{LogFile, LogFileOptions, FLUSH_EVERY};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("log-file-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

const SMALL: LogFileOptions = LogFileOptions {
    max_bytes: 0,
    buffer_bytes: 64 * 1024,
};

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("the log")
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn lines_reach_the_file_in_order_on_flush_and_close() {
    let dir = scratch("order");
    let path = dir.join("logs/server.log");
    let log = LogFile::open(&path, SMALL).expect("opens, making its folder");
    for i in 0..1000 {
        log.write_line(format!("line {i}"));
    }
    log.flush();
    assert_eq!(lines(&path).len(), 1000);
    log.write_line("after the flush".to_owned());
    log.close();
    let got = lines(&path);
    assert_eq!(got.first().map(String::as_str), Some("line 0"));
    assert_eq!(got.last().map(String::as_str), Some("after the flush"));
    // Closed: a later line is dropped, not an error.
    log.write_line("too late".to_owned());
    drop(log);
    assert_eq!(lines(&path).len(), 1001);

    // A second opening appends, and dropping it writes what it holds.
    let log = LogFile::open(&path, SMALL).unwrap();
    log.write_line("next run".to_owned());
    drop(log);
    assert_eq!(lines(&path).len(), 1002);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_writer_flushes_by_itself_within_a_second() {
    let dir = scratch("timer");
    let path = dir.join("a.log");
    let log = LogFile::open(&path, SMALL).unwrap();
    log.write_line("held".to_owned());
    let start = Instant::now();
    while std::fs::read_to_string(&path)
        .unwrap_or_default()
        .is_empty()
    {
        assert!(
            start.elapsed() < FLUSH_EVERY + Duration::from_secs(2),
            "not written"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(lines(&path), ["held"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_past_its_cap_keeps_its_newest_whole_lines_under_one_name() {
    let dir = scratch("cap");
    let path = dir.join("ai-players.log");
    let options = LogFileOptions {
        max_bytes: 10_000,
        buffer_bytes: 512,
    };
    let log = LogFile::open(&path, options).unwrap();
    for i in 0..2000 {
        log.write_line(format!("line {i:05} {}", "x".repeat(30)));
    }
    log.close();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size < 10_000, "{size}");
    assert!(size >= 4_000, "about the newest half is kept: {size}");
    let got = lines(&path);
    assert!(
        got.iter().all(|l| l.starts_with("line ") && l.len() == 41),
        "whole lines only"
    );
    assert_eq!(got.last().unwrap()[..10], *"line 01999");
    // In order, with none missing since the oldest kept.
    let first: usize = got[0][5..10].parse().unwrap();
    assert_eq!(first + got.len(), 2000);
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["ai-players.log"], "no second file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_already_past_its_cap_is_trimmed_when_opened() {
    let dir = scratch("open-big");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("server.log");
    let old: String = (0..1000).map(|i| format!("old {i:04}\n")).collect();
    std::fs::write(&path, &old).unwrap();
    let log = LogFile::open(
        &path,
        LogFileOptions {
            max_bytes: 2_000,
            buffer_bytes: 1024,
        },
    )
    .unwrap();
    log.write_line("new".to_owned());
    log.close();
    let got = lines(&path);
    assert!(std::fs::metadata(&path).unwrap().len() <= 1_010);
    assert_eq!(got[got.len() - 2], "old 0999");
    assert_eq!(got.last().map(String::as_str), Some("new"));
    assert!(got[0].starts_with("old ") && got[0].len() == 8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn options_come_from_megabytes_and_kilobytes() {
    assert_eq!(
        LogFileOptions::from_config(20, 64),
        LogFileOptions {
            max_bytes: 20 * 1024 * 1024,
            buffer_bytes: 64 * 1024
        }
    );
}
