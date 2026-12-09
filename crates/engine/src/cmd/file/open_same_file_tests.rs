//! Opening a file finds the tab that already has it without a disk lookup per open tab.

use super::*;

fn same_file_calls() -> usize {
    crate::file_access::SAME_FILE_CALLS.with(std::cell::Cell::get)
}

fn saved(dir: &std::path::Path, name: &str) -> String {
    let path = dir.join(name).to_string_lossy().into_owned();
    Session::new().execute("file.save", &json!({"path": path})).unwrap();
    path
}

#[test]
fn opening_files_with_other_names_asks_no_disk_question_per_tab() {
    let dir = std::env::temp_dir().join(format!("figcraft-open-same-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let mut s = Session::empty();
    let before = same_file_calls();
    for name in ["One.figcraft", "Two.figcraft", "Three.figcraft", "Four.figcraft"] {
        s.execute("file.open", &json!({"path": saved(&dir, name)})).unwrap();
    }
    assert_eq!(same_file_calls(), before, "no tab has the name of the file being opened");
    assert_eq!(s.docs.len(), 4);
    // The same file through another spelling of its path is still the tab it is.
    let alias = dir.join("sub").join("..").join("Three.figcraft").to_string_lossy().into_owned();
    let opened = s.execute("file.open", &json!({"path": alias})).unwrap();
    assert_eq!((s.docs.len(), opened["index"].as_u64()), (4, Some(2)), "switched to the open tab");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A link to a file (or its short name) has another name than the file: a different name is no proof
/// of a different file there.
#[test]
fn a_file_link_with_another_name_is_the_tab_it_points_to() {
    let dir = std::env::temp_dir().join(format!("figcraft-open-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let real = saved(&dir, "design.figcraft");
    let link = dir.join("latest.figcraft");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&real, &link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&real, &link);
    if made.is_err() {
        // Creating a link can need a privilege the machine doesn't give (Windows without developer mode).
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": real})).unwrap();
    let opened = s.execute("file.open", &json!({"path": link.to_string_lossy()})).unwrap();
    assert_eq!((s.docs.len(), opened["index"].as_u64()), (1, Some(0)), "switched to the open tab, no second one");
    // The reverse: the tab was opened through the link.
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": link.to_string_lossy()})).unwrap();
    s.execute("file.open", &json!({"path": real})).unwrap();
    assert_eq!(s.docs.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// On a file system that folds case, letters beyond ASCII fold too.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_name_that_differs_in_non_ascii_case_is_the_same_file() {
    let dir = std::env::temp_dir().join(format!("figcraft-open-case-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let upper = saved(&dir, "\u{c9}t\u{e9}.figcraft");
    let lower = dir.join("\u{e9}t\u{e9}.figcraft").to_string_lossy().into_owned();
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": upper})).unwrap();
    s.execute("file.open", &json!({"path": lower})).unwrap();
    assert_eq!(s.docs.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A short name (`DESIGN~1.FIG` on Windows) is the file under a name that shares nothing with it; a hard
/// link with such a name stands in for it where no short names exist.
#[test]
fn a_short_name_of_the_file_is_the_tab_it_names() {
    let dir = std::env::temp_dir().join(format!("figcraft-open-short-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let real = saved(&dir, "design.figcraft");
    let short = dir.join("DESIGN~1.figcraft");
    std::fs::hard_link(&real, &short).unwrap();
    let mut s = Session::empty();
    s.execute("file.open", &json!({"path": real})).unwrap();
    s.execute("file.open", &json!({"path": short.to_string_lossy()})).unwrap();
    assert_eq!(s.docs.len(), 1, "no second tab for the same file");
    let _ = std::fs::remove_dir_all(&dir);
}
