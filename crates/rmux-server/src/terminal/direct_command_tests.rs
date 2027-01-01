use std::ffi::OsString;
use std::fs;

use super::*;

struct Fixture {
    root: PathBuf,
    path: OsString,
}

impl Fixture {
    fn new(label: &str, files: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("rmux-direct-{label}-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create fixture directory");
        for file in files {
            fs::write(root.join(file), b"").expect("create fixture file");
        }
        let path = std::env::join_paths([&root]).expect("join fixture PATH");
        Self { root, path }
    }

    fn run(&self, command: &str) -> Option<DirectCommand> {
        direct_command(command, &self.root, &self.path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_program_with_literal_words_runs_directly() {
    let fixture = Fixture::new("literal", &["tend.exe"]);
    let direct = fixture
        .run("tend watch --popup --caller-client '4269' --caller-pane '%9' -h 99%")
        .expect("direct");
    assert_eq!(direct.program, fixture.root.join("tend.exe"));
    assert_eq!(
        direct.args,
        [
            "watch",
            "--popup",
            "--caller-client",
            "4269",
            "--caller-pane",
            "%9",
            "-h",
            "99%"
        ]
    );
}

#[test]
fn a_called_quoted_absolute_path_runs_directly() {
    let fixture = Fixture::new("called", &["it's tool.exe"]);
    let program = fixture.root.join("it's tool.exe");
    let command = format!(
        "& '{}' 'a b' \"c;d\" '$0' 'it''s'",
        program.to_string_lossy().replace('\'', "''")
    );
    let direct = fixture.run(&command).expect("direct");
    assert_eq!(direct.program, program);
    assert_eq!(direct.args, ["a b", "c;d", "$0", "it's"]);
}

#[test]
fn shell_syntax_stays_with_the_shell() {
    let fixture = Fixture::new("syntax", &["tend.exe"]);
    for command in [
        "tend status; tend status",
        "tend status | Out-Null",
        "tend status 2>&1",
        "tend $env:HOME",
        "tend (Get-Date)",
        "tend a,b",
        "tend *.rs",
        "tend ~",
        "tend `n",
        "tend \"$x\"",
        "tend 'unterminated",
        "tend 'a'b",
        "tend a'b'",
        "tend 'say \"hi\"'",
        "tend # comment",
        "tend -- x",
        "tend\nstatus",
        "'tend' status",
        "$x = 1",
        "",
    ] {
        assert_eq!(fixture.run(command), None, "{command}");
    }
}

#[test]
fn names_powershell_resolves_itself_stay_with_the_shell() {
    let fixture = Fixture::new("names", &["sort.exe", "Get-Thing.exe", "echo.exe"]);
    for command in ["sort x", "SORT x", "Get-Thing", "echo hi"] {
        assert_eq!(fixture.run(command), None, "{command}");
    }
    assert!(fixture.run("sort.exe x").is_some());
}

#[test]
fn only_an_executable_powershell_would_pick_is_run() {
    let fixture = Fixture::new("extensions", &["a.ps1", "a.exe", "b.cmd", "c.exe", "c.cmd"]);
    assert_eq!(fixture.run("a"), None);
    assert_eq!(fixture.run("b"), None);
    assert_eq!(fixture.run("missing"), None);
    assert_eq!(
        fixture.run("c").expect("direct").program,
        fixture.root.join("c.exe")
    );
}

#[test]
fn a_missing_working_directory_is_left_to_the_shell() {
    let fixture = Fixture::new("cwd", &["tend.exe"]);
    let missing = fixture.root.join("missing");
    assert_eq!(direct_command("tend", &missing, &fixture.path), None);
}
