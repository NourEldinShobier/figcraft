//! A file can be decoded on a worker thread ahead of `file.open`, which then only makes the tab.

use super::*;

fn dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("figcraft-open-job-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn saved(dir: &std::path::Path, name: &str) -> String {
    let path = dir.join(name).to_string_lossy().into_owned();
    Session::new().execute("file.save", &json!({"path": path})).unwrap();
    path
}

#[test]
fn a_file_decoded_on_a_worker_opens_without_reading_it_again() {
    let dir = dir("worker");
    let path = saved(&dir, "A.figcraft");
    let mut s = Session::empty();
    let params = json!({"path": path});
    let job = s.open_job(&params).unwrap().expect("a file that is not open has something to decode");
    let done = std::thread::spawn(move || job.run()).join().unwrap();
    s.preload(done);
    assert!(s.docs.is_empty(), "decoding opens no tab");
    let opened = s.execute("file.open", &params).unwrap();
    assert_eq!((s.docs.len(), opened["index"].as_u64()), (1, Some(0)));
    assert!(opened["summary"]["pages"].as_u64().unwrap() >= 1, "the import summary is there as for a plain open");
    assert!(s.preloaded.is_empty(), "the decoded copy is used once");
    // A file gone from disk since the decode is not shown from the old decode: it is read again, and that fails.
    let mut s = Session::empty();
    s.preload(s.open_job(&params).unwrap().unwrap().run());
    std::fs::remove_file(&path).unwrap();
    assert!(s.execute("file.open", &params).is_err());
    assert!(s.docs.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_cannot_be_decoded_fails_as_a_plain_open_does() {
    let dir = dir("bad");
    let path = dir.join("Broken.figcraft").to_string_lossy().into_owned();
    std::fs::write(&path, b"not a document").unwrap();
    let plain = Session::empty().execute("file.open", &json!({"path": path})).unwrap_err().to_string();
    let mut s = Session::empty();
    let params = json!({"path": path});
    s.preload(s.open_job(&params).unwrap().unwrap().run());
    let after_worker = s.execute("file.open", &params).unwrap_err().to_string();
    assert_eq!(after_worker, plain);
    assert!(s.docs.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_is_decoded_for_a_file_that_is_open() {
    let dir = dir("none");
    let path = saved(&dir, "B.figcraft");
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": path})).unwrap();
    assert!(s.open_job(&json!({"path": path})).unwrap().is_none(), "the tab exists: file.open only switches to it");
    let _ = std::fs::remove_dir_all(&dir);
}

const SVG: &str =
    "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PHJlY3Qgd2lkdGg9IjEwIiBoZWlnaHQ9IjEwIi8+PC9zdmc+";

#[test]
fn a_file_given_as_data_decodes_on_a_worker_and_opens_from_it() {
    let params = json!({"name": "x.svg", "data": SVG});
    let mut s = Session::empty();
    let job = s.open_job(&params).unwrap().expect("data has something to decode");
    assert!(job.is_data());
    s.preload(std::thread::spawn(move || job.run()).join().unwrap());
    let out = s.execute("file.open", &params).unwrap();
    assert_eq!(s.docs.len(), 1);
    assert!(out.get("summary").is_some());
    assert!(s.take_preloaded("x.svg", true).is_none(), "the decoded file is used once");
    assert!(s.prefs.recent_files.is_empty(), "data has no file to remember");
}

#[test]
fn a_preloaded_path_is_not_taken_by_data_of_the_same_name() {
    let dir = dir("same");
    let path = saved(&dir, "x.figcraft");
    let mut s = Session::empty();
    s.preload(s.open_job(&json!({"path": path})).unwrap().unwrap().run());
    s.preload(s.open_job(&json!({"name": path, "data": SVG})).unwrap().unwrap().run());
    assert!(s.take_preloaded(&path, false).is_some());
    assert!(s.take_preloaded(&path, true).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_path_outside_the_roots_is_refused_before_any_decoding() {
    let dir = dir("roots");
    let path = saved(&dir, "C.figcraft");
    let roots = std::sync::Arc::new(crate::file_access::Roots::none());
    let refused = crate::file_access::confined(Some(&roots), || Session::empty().open_job(&json!({"path": path})));
    assert!(refused.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
