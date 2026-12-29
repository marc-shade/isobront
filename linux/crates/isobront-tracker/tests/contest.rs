//! The tests of `tracker/contest`, run with the `isobront-tracker` of this build.
//!
//! Gaps / not covered: they call no AI program. They need `python3` with
//! PyGObject, bubblewrap (`bwrap`), `dbus-daemon` and `xdg-dbus-proxy`, and fail
//! without them.
use std::{fs, path::PathBuf, process::Command};

fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tracker/contest/test_contest.py")
}

/// Runs the tests of one class.
fn run(class: &str) {
    let done = Command::new("python3")
        .arg("-B")
        .arg(script())
        .arg(class)
        .env("ISOBRONT_TRACKER", env!("CARGO_BIN_EXE_isobront-tracker"))
        .output()
        .expect("python3");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

macro_rules! classes {
    ($($test:ident: $class:literal,)*) => {
        $(#[test]
        fn $test() {
            run($class);
        })*
        const CLASSES: &[&str] = &[$($class),*];
    };
}

classes! {
    the_brief: "TheBrief",
    the_contestants: "TheContestants",
    one_call: "OneCall",
    the_keyring: "TheKeyring",
    the_rounds: "TheRounds",
    the_listening: "TheListening",
    the_judges: "TheJudges",
    the_page: "ThePage",
    the_commands: "TheCommands",
    the_trial: "TheTrial",
}

#[test]
fn no_class_with_tests_is_left_out() {
    let script = fs::read_to_string(script()).unwrap();
    let classes = script.split("\nclass ").skip(1).filter(|class| class.contains("\n    def test_"));
    let names: Vec<_> = classes.map(|class| class.split('(').next().unwrap()).collect();
    assert_eq!(names, CLASSES);
}
