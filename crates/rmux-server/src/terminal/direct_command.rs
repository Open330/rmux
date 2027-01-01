//! Runs a job command without PowerShell when the line only names a program.
//!
//! `pwsh -NoProfile` costs about half a second per start, and run-shell,
//! status jobs and popup commands pay it even for `tool --flag`. A line is
//! run directly only when PowerShell would do nothing but start that
//! executable with those words; anything else stays with the shell.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Names PowerShell resolves to an alias, function or keyword before it
/// searches `PATH`.
const SHELL_NAMES: &[&str] = &[
    "ac",
    "asnp",
    "begin",
    "break",
    "cat",
    "catch",
    "cd",
    "chdir",
    "class",
    "clc",
    "clear",
    "clhy",
    "cli",
    "clp",
    "cls",
    "clv",
    "cnsn",
    "compare",
    "continue",
    "copy",
    "cp",
    "cpi",
    "cpp",
    "curl",
    "cvpa",
    "data",
    "dbp",
    "del",
    "diff",
    "dir",
    "dnsn",
    "do",
    "dynamicparam",
    "ebp",
    "echo",
    "else",
    "elseif",
    "end",
    "enum",
    "epal",
    "epcsv",
    "epsn",
    "erase",
    "etsn",
    "exit",
    "exsn",
    "fc",
    "fhx",
    "filter",
    "finally",
    "fl",
    "for",
    "foreach",
    "ft",
    "function",
    "fw",
    "gal",
    "gbp",
    "gc",
    "gcb",
    "gci",
    "gcim",
    "gcm",
    "gcs",
    "gdr",
    "gerr",
    "ghy",
    "gi",
    "gin",
    "gjb",
    "gl",
    "gm",
    "gmo",
    "gp",
    "gps",
    "gpv",
    "group",
    "gsn",
    "gsnp",
    "gsv",
    "gtz",
    "gu",
    "gv",
    "gwmi",
    "h",
    "help",
    "history",
    "icim",
    "icm",
    "iex",
    "ihy",
    "if",
    "ii",
    "ipal",
    "ipcsv",
    "ipmo",
    "ipsn",
    "irm",
    "ise",
    "iwmi",
    "iwr",
    "kill",
    "lp",
    "ls",
    "man",
    "md",
    "measure",
    "mi",
    "mkdir",
    "more",
    "mount",
    "move",
    "mp",
    "mv",
    "nal",
    "ndr",
    "ni",
    "nmo",
    "npssc",
    "nsn",
    "nv",
    "ogv",
    "oh",
    "oss",
    "param",
    "pause",
    "popd",
    "process",
    "prompt",
    "ps",
    "pushd",
    "pwd",
    "r",
    "rbp",
    "rcjb",
    "rcsn",
    "rd",
    "rdr",
    "ren",
    "return",
    "ri",
    "rjb",
    "rm",
    "rmdir",
    "rmo",
    "rni",
    "rnp",
    "rp",
    "rsn",
    "rsnp",
    "rujb",
    "rv",
    "rvpa",
    "rwmi",
    "sajb",
    "sal",
    "saps",
    "sasv",
    "sbp",
    "sc",
    "scb",
    "select",
    "set",
    "shcm",
    "si",
    "sl",
    "sleep",
    "sls",
    "sort",
    "sp",
    "spjb",
    "spps",
    "spsv",
    "start",
    "stz",
    "sujb",
    "sv",
    "switch",
    "swmi",
    "tee",
    "throw",
    "trap",
    "trcm",
    "try",
    "type",
    "until",
    "using",
    "wget",
    "where",
    "while",
    "wjb",
    "write",
];

/// A program and its arguments that need no shell.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct DirectCommand {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
}

/// Returns how to start `command` directly, or `None` to leave it to PowerShell.
pub(super) fn direct_command(
    command: &str,
    cwd: &Path,
    search_path: &OsStr,
) -> Option<DirectCommand> {
    let (words, called) = literal_words(command)?;
    let (name, args) = words.split_first()?;
    // A quoted program without `&` is a string expression, not a command.
    if name.quoted && !called {
        return None;
    }
    if !cwd.is_dir() {
        return None;
    }
    Some(DirectCommand {
        program: find_executable(&name.text, search_path)?,
        args: args.iter().map(|word| word.text.clone()).collect(),
    })
}

struct Word {
    text: String,
    quoted: bool,
}

/// Splits a line into words PowerShell would pass on unchanged, and says
/// whether it began with the call operator.
fn literal_words(command: &str) -> Option<(Vec<Word>, bool)> {
    let command = command.trim();
    let (command, called) = match command.strip_prefix("& ") {
        Some(rest) => (rest, true),
        None => (command, false),
    };
    // PowerShell also treats typographic quotes as quotes.
    if command
        .chars()
        .any(|c| c.is_control() || ('\u{2018}'..='\u{201f}').contains(&c))
    {
        return None;
    }
    let mut words = Vec::new();
    let mut chars = command.chars().peekable();
    while let Some(&first) = chars.peek() {
        if first == ' ' {
            chars.next();
            continue;
        }
        let mut text = String::new();
        let quoted = matches!(first, '\'' | '"');
        if quoted {
            chars.next();
            loop {
                let c = chars.next()?;
                if c == first {
                    if chars.peek() != Some(&first) {
                        break;
                    }
                    chars.next();
                }
                // Embedded double quotes are re-escaped differently between
                // PowerShell versions; expansions need the shell.
                if c == '"' || (first == '"' && matches!(c, '$' | '`')) {
                    return None;
                }
                text.push(c);
            }
            if chars.peek().is_some_and(|&c| c != ' ') {
                return None;
            }
        } else {
            if matches!(first, '#' | '@') {
                return None;
            }
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                if "$`(){};|&<>,\"'*?[]~".contains(c) {
                    return None;
                }
                text.push(c);
                chars.next();
            }
            if text == "--%" || text == "--" {
                return None;
            }
        }
        words.push(Word { text, quoted });
    }
    Some((words, called))
}

/// Finds the `.exe` PowerShell would run for `name`.
fn find_executable(name: &str, search_path: &OsStr) -> Option<PathBuf> {
    let path = Path::new(name);
    let has_exe = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    if name.contains(['\\', '/']) {
        return (path.is_absolute() && has_exe && path.is_file()).then(|| path.to_path_buf());
    }
    // Verb-Noun names are cmdlets or functions as far as this check can tell.
    if name.is_empty() || name.contains([':', '-']) {
        return None;
    }
    if SHELL_NAMES
        .iter()
        .any(|shell_name| shell_name.eq_ignore_ascii_case(name))
    {
        return None;
    }
    for directory in std::env::split_paths(search_path) {
        if !directory.is_absolute() {
            continue;
        }
        if has_exe {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            continue;
        }
        let candidate = |extension: &str| directory.join(format!("{name}.{extension}"));
        if candidate("ps1").is_file() || candidate("com").is_file() {
            return None;
        }
        if candidate("exe").is_file() {
            return Some(candidate("exe"));
        }
        if candidate("bat").is_file() || candidate("cmd").is_file() {
            return None;
        }
    }
    None
}

#[cfg(test)]
#[path = "direct_command_tests.rs"]
mod tests;
