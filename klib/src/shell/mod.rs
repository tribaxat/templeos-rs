//! The modern profile's command shell, AD9 (docs/AD9-Shell-Contract.md): phases 2 and 3,
//! tokenize and classify one command line, here; phases 4 and 5, expansion and limits, in
//! `expand`. Words keep their quoted and unquoted parts and their source span for expansion.
//! The shell application resolves commands, opens redirections and runs what this returns.

use alloc::{vec, vec::Vec};
use core::mem;

pub mod expand;

// Keep examples as display text. Neither caller needs a launcher or an evaluator.
const EXAMPLES: &[(&str, &str)] = &[
    ("cd /Sample", "Change directory. Use an existing path."),
    ("clear", "Erase scrollback, keeping history and the draft."),
    ("echo hello", "Print arguments separated by spaces."),
    (
        "help grep",
        "Search commands, examples and shortcuts offline.",
    ),
    ("kill 42", "End a live PID from ps. Requires permission."),
    ("ps", "List visible processes and their IDs."),
    ("unset HOME", "Remove a shell variable."),
    ("pwd", "Show the current directory."),
    ("ls -l /Sample", "List files with sizes."),
    (
        "cp hello.txt copy.txt",
        "Copy a file. Add -n to avoid replacement.",
    ),
    (
        "mkdir notes",
        "Create a directory. Use -p for missing parents.",
    ),
    ("cat hello.txt", "Print a file or read standard input."),
    (
        "grep -in hello hello.txt",
        "Search for text ignoring case with line numbers.",
    ),
    ("find . -name '*.txt'", "Find files by name (optional)."),
    ("mv old.txt new.txt", "Rename a file (optional)."),
    ("rm copy.txt", "Delete a file permanently (optional)."),
    (
        "head -n 3 hello.txt",
        "Print the first three lines (optional).",
    ),
    (
        "tail -n 3 hello.txt",
        "Print the last three lines (optional).",
    ),
    ("wc -l hello.txt", "Count newline bytes (optional)."),
    ("sort hello.txt", "Order lines by byte value (optional)."),
    (
        "uniq hello.txt",
        "Remove adjacent repeated lines (optional).",
    ),
    (
        "diff old.txt new.txt",
        "Compare files. Status 1 means different (optional).",
    ),
    (
        "shell",
        "Start a nested command interpreter. Ctrl+C cancels it.",
    ),
    ("Term", "Open Terminal. Ctrl+K shows help for the draft."),
    (
        "Edit hello.txt",
        "Open a file. Ctrl+S saves and Esc closes.",
    ),
    ("Files", "Browse files and open documents."),
    ("Logs", "Inspect system logs."),
    (
        "Settings",
        "Open preferences. Shortcuts lists current bindings.",
    ),
    ("Tasks", "Inspect processes and resource use. Esc closes."),
    (
        "build Hello 1",
        "Compile in a project directory. Needs the compiler volume.",
    ),
    ("wasi run hello.wasm", "Run a WebAssembly module."),
    ("Agent Sample", "Start the developer agent for a project."),
    (
        "AgentPanel",
        "Open the agent panel and enter a project name.",
    ),
    (
        "RBuild check Sample $KEY",
        "Verify a stored build. Set KEY to the service's pinned public key in hex.",
    ),
];

const SHORTCUTS: &[&str] = &[
    "Alt+Tab / Alt+Shift+Tab  Switch windows",
    "Ctrl+K  Help for the draft command or selected text",
    "Ctrl+C  Copy selection or cancel",
    "Ctrl+D  End input",
    "Ctrl+Left, Right  Start or end of line",
    "Ctrl+T  New tab",
    "Ctrl+W  Close pane",
    "Ctrl+Tab / Ctrl+Shift+Tab  Next / previous tab",
    "Ctrl++, Ctrl+=  Larger text",
    "Ctrl+-, Ctrl+0  Normal text",
    "Ctrl+H, Ctrl+J  Split pane",
    "Ctrl+O  Next pane",
    "Ctrl+R  Search history",
    "Ctrl+F  Find in scrollback",
    "Ctrl+G  Open location in Edit",
    "Ctrl+Q  Quit Terminal",
    "Tab  Complete a name. Up / Down  Recall commands",
    "Shift+Up / Shift+Down  Scroll output",
];

/// Read the first command without substituting variables, globbing or opening files.
/// A partially typed quote can still identify a literal command.
#[allow(dead_code, reason = "Only Terminal reads drafts")]
pub fn draft_topic(line: &[u8]) -> Vec<u8> {
    let parsed = match parse(line) {
        Err(e) if e.kind == ErrorKind::UnterminatedQuote => {
            parse(&[line, &line[e.at..=e.at]].concat())
        }
        Err(e) if e.kind == ErrorKind::MissingTarget => parse(&line[..e.at]),
        result => result,
    };
    let mut topic = Vec::new();
    if let Ok(stages) = parsed
        && let Some(word) = stages.first().and_then(|s| s.words.first())
    {
        for part in &word.parts {
            let Part::Lit { bytes, quoted } = part else {
                return Vec::new();
            };
            if !quoted && bytes.iter().any(|b| matches!(b, b'*' | b'?')) {
                return Vec::new();
            }
            topic.extend_from_slice(bytes);
        }
    }
    topic
}

pub fn help_with_keys(query: &[u8], get: impl Fn(&[u8], &mut [u8]) -> i64) -> Vec<u8> {
    let query = query.trim_ascii();
    let mut out = Vec::new();
    if query.is_empty() {
        out.extend_from_slice(b"Offline help   help grep | help keys | Ctrl+K on a draft\n");
        out.extend_from_slice(
            b"Search by name or text. Shift+Up/Down scrolls. Apps vary by image.\n",
        );
        for group in EXAMPLES.chunks(8) {
            for (example, _) in group {
                out.extend_from_slice(
                    example
                        .split_ascii_whitespace()
                        .next()
                        .unwrap_or("")
                        .as_bytes(),
                );
                out.push(b' ');
            }
            out.push(b'\n');
        }
        return out;
    }
    let contains = |s: &str| {
        s.as_bytes()
            .windows(query.len())
            .any(|w| w.eq_ignore_ascii_case(query))
    };
    let named = |s: &str| {
        s.split_ascii_whitespace()
            .next()
            .is_some_and(|n| n.as_bytes().eq_ignore_ascii_case(query))
    };
    let exact = EXAMPLES.iter().any(|(s, _)| named(s));
    for &(example, description) in EXAMPLES {
        if named(example) || (!exact && (contains(example) || contains(description))) {
            out.extend_from_slice(description.as_bytes());
            out.extend_from_slice(b"\n  Example: ");
            out.extend_from_slice(example.as_bytes());
            out.push(b'\n');
        }
    }
    let all_keys = query.eq_ignore_ascii_case(b"keys") || query.eq_ignore_ascii_case(b"shortcuts");
    // Call 56 enumerates effective, movable bindings. Never cache a previous mapping.
    for n in 0..64 {
        let mut buf = [0; 64];
        let len = get(alloc::format!("keys.{n}").as_bytes(), &mut buf);
        let Some(row) = buf
            .get(..len as usize)
            .and_then(|b| core::str::from_utf8(b).ok())
            .and_then(|s| s.trim_end().strip_prefix("key."))
            .and_then(|s| s.split_once('='))
        else {
            break;
        };
        let (name, key) = row;
        let action = name.replace('_', " ");
        if all_keys || contains(key) || contains(&action) || contains(name) {
            out.extend_from_slice(alloc::format!("{key}  Desktop: {action}\n").as_bytes());
        }
    }
    if !exact {
        for key in SHORTCUTS {
            if all_keys || contains(key) {
                out.extend_from_slice(key.as_bytes());
                out.push(b'\n');
            }
        }
    }
    if out.is_empty() {
        out.extend_from_slice(b"No matches. Try help, help grep or help keys.\n");
    }
    out
}

#[test]
fn offline_help() {
    let help = |q: &[u8]| help_with_keys(q, |_, _| -1);
    for &(example, description) in EXAMPLES {
        let name = example.split_ascii_whitespace().next().unwrap_or_default();
        assert!(!name.is_empty() && !description.is_empty());
        assert!(parse(example.as_bytes()).is_ok(), "{example}");
        assert!(
            help(name.as_bytes()).ends_with(alloc::format!("  Example: {example}\n").as_bytes())
        );
    }
    for name in expand::BUILTINS {
        assert!(help(name).split(|&c| c == b'\n').any(|line| {
            line.strip_prefix(b"  Example: ")
                .is_some_and(|s| s.split(u8::is_ascii_whitespace).next() == Some(name))
        }));
    }
    assert!(help(b"LINE NUMBERS").ends_with(b"  Example: grep -in hello hello.txt\n"));
    assert!(help(b"split pane").starts_with(b"Ctrl+H"));
    assert!(help(b"  ").starts_with(b"Offline help"));
    assert!(help(b"stale | rm >out").starts_with(b"No matches"));
}

#[test]
fn contextual_help() {
    for line in [b"*".as_slice(), b"X=1 c?t", b"'ca'*", b"echo?"] {
        let topic = draft_topic(line);
        assert!(help_with_keys(&topic, |_, _| -1).starts_with(b"Offline help"));
    }
    for line in [b"'*?'".as_slice(), b"\"*?\"", br"\*\?"] {
        assert_eq!(draft_topic(line), b"*?");
    }
    assert_eq!(draft_topic(b"X=1 cat hello.txt"), b"cat");
    assert_eq!(draft_topic(b"cat *.txt"), b"cat");
    for line in [
        b"X=1 echo hello".as_slice(),
        b"'echo' hello",
        b"e\"ch\"o",
        b"X=1 'echo",
        b"echo >",
    ] {
        assert_eq!(draft_topic(line), b"echo");
    }
    for line in [b"".as_slice(), b"X=1", b"$CMD", b"echo$X", b"'"] {
        assert!(draft_topic(line).is_empty());
    }
    for key in ["Super+K", "Super+J", "Super+K"] {
        let read = |name: &[u8], buf: &mut [u8]| {
            if name != b"keys.0" {
                return -1;
            }
            let row = alloc::format!("key.keys={key}\n");
            buf[..row.len()].copy_from_slice(row.as_bytes());
            row.len() as i64
        };
        let result = help_with_keys(b"keys", read);
        assert!(result.starts_with(alloc::format!("{key}  Desktop: keys\n").as_bytes()));
        assert!(result.windows(6).any(|w| w == b"Ctrl+K"));
        assert_eq!(
            help_with_keys(key.as_bytes(), read),
            alloc::format!("{key}  Desktop: keys\n").as_bytes()
        );
        if key == "Super+J" {
            assert!(help_with_keys(b"Super+K", read).starts_with(b"No matches"));
        }
    }
}

/// Only positive decimal process IDs fit the GUI26 records.
pub fn kill_pid(args: &[Vec<u8>]) -> Option<u32> {
    let [id] = args else { return None };
    if !id.iter().all(u8::is_ascii_digit) {
        return None;
    }
    core::str::from_utf8(id)
        .ok()?
        .parse()
        .ok()
        .filter(|&n| n != 0)
}

pub fn echo(args: &[Vec<u8>]) -> Vec<u8> {
    let mut line = args.join(&b' ');
    line.push(b'\n');
    line
}

#[test]
fn terminal_commands() {
    assert_eq!(echo(&[]), b"\n");
    assert_eq!(
        echo(&[b"a b".to_vec(), vec![], b"-n".to_vec()]),
        b"a b  -n\n"
    );
    assert_eq!(kill_pid(&[]), None);
    assert_eq!(kill_pid(&[vec![b'1'], vec![b'2']]), None);
    for id in ["", "+1", "-1", "0", " 1", "1a", "4294967296"] {
        assert_eq!(kill_pid(&[id.as_bytes().to_vec()]), None);
    }
    assert_eq!(kill_pid(&[b"01".to_vec()]), Some(1));
    assert_eq!(kill_pid(&[b"4294967295".to_vec()]), Some(u32::MAX));
}

/// Contract "Limits": line length in bytes, without the newline.
pub const MAX_LINE: usize = 4096;
/// Contract "Limits": pipeline stages.
pub const MAX_STAGES: usize = 8;
/// Contract "Limits": arguments per command, name included. Checked here on words, which
/// is exact as a lower bound: expansion never turns one word into fewer than one argument.
pub const MAX_ARGS: usize = 256;

/// A piece of a word. Adjacent literal bytes with the same quoting are merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// Literal bytes; `quoted` when they came from quotes or a backslash escape.
    Lit { bytes: Vec<u8>, quoted: bool },
    /// `$NAME` or `${NAME}`, quoted or not; the value is literal either way.
    Var(Vec<u8>),
    /// `$?`.
    Status,
}

/// A word with its byte span in the line. No parts means an empty word (`''`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    In,        // <
    Out,       // >
    Append,    // >>
    Err,       // 2>
    ErrAppend, // 2>>
    ErrToOut,  // 2>&1, no target
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redir {
    pub op: Op,
    pub at: usize,
    /// `None` only for `Op::ErrToOut`.
    pub target: Option<Word>,
}

/// `NAME=value`. The value keeps its parts; it is expanded without globbing later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assign {
    pub name: Vec<u8>,
    pub value: Vec<Part>,
    pub start: usize,
}

/// One pipeline stage. `words[0]` is the command name. Redirections stay in line order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stage {
    pub assigns: Vec<Assign>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

/// Every parser error is a shell error with status 2 (contract "Exit status").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    LineTooLong,
    Nul,
    ControlByte,
    UnterminatedQuote,
    TrailingBackslash,
    Reserved,
    FdNumber,
    BadDup,
    MissingTarget,
    EmptyStage,
    MissingCommand,
    DuplicateStream,
    PipeRedirect,
    TooManyStages,
    TooManyArgs,
    // Phases 4 and 5 (`expand`).
    Unset,
    Unmatched,
    Ambiguous,
    EmptyTarget,
    TooManyMatches,
    DirLimit,
    ArgTooLong,
    ArgBytes,
    VarLimit,
    BuiltinInPipeline,
    AssignBuiltin,
}

impl ErrorKind {
    /// The shell's diagnostic for the error, after `shell: `.
    pub fn message(self) -> &'static str {
        match self {
            Self::LineTooLong => "line longer than 4096 bytes",
            Self::Nul => "NUL byte in the line",
            Self::ControlByte => "unquoted control byte",
            Self::UnterminatedQuote => "unterminated quote",
            Self::TrailingBackslash => "backslash at the end of the line",
            Self::Reserved => "reserved syntax",
            Self::FdNumber => "file descriptor numbers are reserved",
            Self::BadDup => "bad 2>&1",
            Self::MissingTarget => "missing redirection target",
            Self::EmptyStage => "empty pipeline stage",
            Self::MissingCommand => "missing command",
            Self::DuplicateStream => "stream redirected twice",
            Self::PipeRedirect => "redirection conflicts with the pipe",
            Self::TooManyStages => "more than 8 pipeline stages",
            Self::TooManyArgs => "more than 256 arguments",
            Self::Unset => "unset variable",
            Self::Unmatched => "no match for pattern",
            Self::Ambiguous => "ambiguous redirect",
            Self::EmptyTarget => "empty redirection target",
            Self::TooManyMatches => "more than 1024 matches",
            Self::DirLimit => "pattern reads more than 16384 directory entries",
            Self::ArgTooLong => "argument longer than 4096 bytes",
            Self::ArgBytes => "arguments exceed 64 KiB",
            Self::VarLimit => "variable limit exceeded",
            Self::BuiltinInPipeline => "built-in in a pipeline",
            Self::AssignBuiltin => "assignment before a built-in",
        }
    }
}

/// A shell error: its kind, the byte of the line it is found at, and for the diagnostic what
/// it names (a variable, a pattern, a target) and the stage, from 1, of an expansion error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub at: usize,
    pub detail: Vec<u8>,
    pub stage: usize,
}

impl Error {
    pub fn new(kind: ErrorKind, at: usize) -> Self {
        Self {
            kind,
            at,
            detail: Vec::new(),
            stage: 0,
        }
    }

    /// The error naming `what`.
    pub fn naming(mut self, what: &[u8]) -> Self {
        self.detail = what.to_vec();
        self
    }
}

fn err<T>(kind: ErrorKind, at: usize) -> Result<T, Error> {
    Err(Error::new(kind, at))
}

enum Tok {
    Word(Word),
    Pipe(usize),
    Redir(Op, usize),
}

fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_ctrl(c: u8) -> bool {
    c < 0x20 || c == 0x7f
}

fn push_lit(parts: &mut Vec<Part>, c: u8, quoted: bool) {
    if let Some(Part::Lit { bytes, quoted: q }) = parts.last_mut()
        && *q == quoted
    {
        bytes.push(c);
        return;
    }
    parts.push(Part::Lit {
        bytes: vec![c],
        quoted,
    });
}

/// Parses one line. `Ok` with no stages is a blank line: nothing runs.
pub fn parse(line: &[u8]) -> Result<Vec<Stage>, Error> {
    if line.len() > MAX_LINE {
        return err(ErrorKind::LineTooLong, MAX_LINE);
    }
    if let Some(at) = line.iter().position(|&c| c == 0) {
        return err(ErrorKind::Nul, at);
    }
    let toks = lex(line)?;
    if toks.is_empty() {
        return Ok(Vec::new());
    }
    let mut groups = Vec::new();
    let mut cur = Vec::new();
    for t in toks {
        match t {
            Tok::Pipe(at) if cur.is_empty() => return err(ErrorKind::EmptyStage, at),
            Tok::Pipe(_) => groups.push(mem::take(&mut cur)),
            t => cur.push(t),
        }
    }
    if cur.is_empty() {
        return err(ErrorKind::EmptyStage, line.len());
    }
    groups.push(cur);
    if groups.len() > MAX_STAGES {
        return err(ErrorKind::TooManyStages, 0);
    }
    let n = groups.len();
    let mut stages = Vec::with_capacity(n);
    for (k, g) in groups.into_iter().enumerate() {
        stages.push(stage(g, k, n, line.len())?);
    }
    Ok(stages)
}

fn stage(toks: Vec<Tok>, k: usize, n: usize, end: usize) -> Result<Stage, Error> {
    let mut st = Stage::default();
    let mut first = 0;
    let mut streams = [false; 3];
    let mut it = toks.into_iter();
    while let Some(t) = it.next() {
        match t {
            Tok::Pipe(_) => unreachable!(), // `parse` split the stages at every pipe
            Tok::Redir(op, at) => {
                let target = match op {
                    Op::ErrToOut => None,
                    _ => match it.next() {
                        Some(Tok::Word(w)) => Some(w),
                        _ => return err(ErrorKind::MissingTarget, at),
                    },
                };
                let fd = match op {
                    Op::In => 0,
                    Op::Out | Op::Append => 1,
                    _ => 2,
                };
                if mem::replace(&mut streams[fd], true) {
                    return err(ErrorKind::DuplicateStream, at);
                }
                if (fd == 0 && k > 0) || (fd == 1 && k + 1 < n) {
                    return err(ErrorKind::PipeRedirect, at);
                }
                st.redirs.push(Redir { op, at, target });
            }
            Tok::Word(w) => {
                if st.words.is_empty() {
                    if let Some(a) = assignment(&w) {
                        st.assigns.push(a);
                        continue;
                    }
                    first = w.start;
                }
                st.words.push(w);
            }
        }
    }
    if st.words.is_empty() && (n > 1 || !st.redirs.is_empty()) {
        return err(ErrorKind::MissingCommand, end);
    }
    if st.words.len() > MAX_ARGS {
        return err(ErrorKind::TooManyArgs, first);
    }
    Ok(st)
}

/// `NAME=` must be unquoted and lead the word (contract "Assignments").
fn assignment(w: &Word) -> Option<Assign> {
    let Some(Part::Lit {
        bytes,
        quoted: false,
    }) = w.parts.first()
    else {
        return None;
    };
    let eq = bytes.iter().position(|&c| c == b'=')?;
    if eq == 0 || !is_name_start(bytes[0]) || !bytes[..eq].iter().all(|&c| is_name(c)) {
        return None;
    }
    let mut value = Vec::new();
    if eq + 1 < bytes.len() {
        value.push(Part::Lit {
            bytes: bytes[eq + 1..].to_vec(),
            quoted: false,
        });
    }
    value.extend(w.parts[1..].iter().cloned());
    Some(Assign {
        name: bytes[..eq].to_vec(),
        value,
        start: w.start,
    })
}

fn lex(s: &[u8]) -> Result<Vec<Tok>, Error> {
    let mut toks = Vec::new();
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b' ' | b'\t' => i += 1,
            b'|' => {
                toks.push(Tok::Pipe(i));
                i += 1;
            }
            b'<' | b'>' => {
                let (op, len) = redir_op(s, i, false)?;
                toks.push(Tok::Redir(op, i));
                i += len;
            }
            c if c.is_ascii_digit() => {
                let digits = s[i..].iter().take_while(|c| c.is_ascii_digit()).count();
                match s.get(i + digits) {
                    Some(b'>') if digits == 1 && c == b'2' => {
                        let (op, len) = redir_op(s, i + 1, true)?;
                        toks.push(Tok::Redir(op, i));
                        i += 1 + len;
                    }
                    Some(b'<' | b'>') => return err(ErrorKind::FdNumber, i),
                    _ => i = word(s, i, &mut toks)?,
                }
            }
            _ => i = word(s, i, &mut toks)?,
        }
    }
    Ok(toks)
}

/// The operator at `s[j]`, which is `<` or `>`; `fd2` when a leading `2` was consumed.
/// Returns the operator and its length from `j`.
fn redir_op(s: &[u8], j: usize, fd2: bool) -> Result<(Op, usize), Error> {
    let next = s.get(j + 1).copied();
    if s[j] == b'<' {
        return match next {
            Some(b'<' | b'>' | b'&') => err(ErrorKind::Reserved, j),
            _ => Ok((Op::In, 1)),
        };
    }
    match next {
        Some(b'>') => Ok((if fd2 { Op::ErrAppend } else { Op::Append }, 2)),
        Some(b'&') if fd2 && s.get(j + 2) == Some(&b'1') => match s.get(j + 3) {
            None | Some(b' ' | b'\t' | b'|' | b'<' | b'>') => Ok((Op::ErrToOut, 3)),
            Some(_) => err(ErrorKind::BadDup, j + 3),
        },
        Some(b'&' | b'|') => err(ErrorKind::Reserved, j),
        _ => Ok((if fd2 { Op::Err } else { Op::Out }, 1)),
    }
}

/// Lexes the word that starts at `start` and returns the index after it.
fn word(s: &[u8], start: usize, toks: &mut Vec<Tok>) -> Result<usize, Error> {
    let mut parts = Vec::new();
    let mut i = start;
    let mut star = false; // the previous byte was an unquoted `*`
    while i < s.len() {
        let c = s[i];
        let was_star = mem::replace(&mut star, false);
        match c {
            b' ' | b'\t' | b'|' | b'<' | b'>' => break,
            b'\'' => {
                let Some(len) = s[i + 1..].iter().position(|&c| c == b'\'') else {
                    return err(ErrorKind::UnterminatedQuote, i);
                };
                for &q in &s[i + 1..i + 1 + len] {
                    push_lit(&mut parts, q, true);
                }
                i += len + 2;
            }
            b'"' => i = double(s, i, &mut parts)?,
            b'\\' => {
                let Some(&e) = s.get(i + 1) else {
                    return err(ErrorKind::TrailingBackslash, i);
                };
                push_lit(&mut parts, e, true);
                i += 2;
            }
            b'$' => i = var(s, i, &mut parts)?,
            b'`' | b';' | b'&' | b'(' | b')' | b'[' => return err(ErrorKind::Reserved, i),
            b'#' | b'~' if i == start => return err(ErrorKind::Reserved, i),
            b'*' if was_star => return err(ErrorKind::Reserved, i - 1),
            c if is_ctrl(c) => return err(ErrorKind::ControlByte, i),
            c => {
                star = c == b'*';
                push_lit(&mut parts, c, false);
                i += 1;
            }
        }
    }
    toks.push(Tok::Word(Word {
        start,
        end: i,
        parts,
    }));
    Ok(i)
}

/// The double-quoted part opened at `s[open]`; returns the index after its closing quote.
fn double(s: &[u8], open: usize, parts: &mut Vec<Part>) -> Result<usize, Error> {
    let mut i = open + 1;
    loop {
        match s.get(i).copied() {
            None => return err(ErrorKind::UnterminatedQuote, open),
            Some(b'"') => return Ok(i + 1),
            Some(b'\\') => match s.get(i + 1).copied() {
                Some(e @ (b'"' | b'\\' | b'$' | b'`')) => {
                    push_lit(parts, e, true);
                    i += 2;
                }
                _ => {
                    push_lit(parts, b'\\', true);
                    i += 1;
                }
            },
            Some(b'$') => i = var(s, i, parts)?,
            Some(b'`') => return err(ErrorKind::Reserved, i),
            Some(c) => {
                push_lit(parts, c, true);
                i += 1;
            }
        }
    }
}

/// The reference at `s[i]`, which is `$`; returns the index after it.
fn var(s: &[u8], i: usize, parts: &mut Vec<Part>) -> Result<usize, Error> {
    let name_len = |from: usize| s[from..].iter().take_while(|&&c| is_name(c)).count();
    match s.get(i + 1).copied() {
        Some(b'?') => {
            parts.push(Part::Status);
            Ok(i + 2)
        }
        Some(c) if is_name_start(c) => {
            let n = name_len(i + 1);
            parts.push(Part::Var(s[i + 1..i + 1 + n].to_vec()));
            Ok(i + 1 + n)
        }
        Some(b'{') if s.get(i + 2).is_some_and(|&c| is_name_start(c)) => {
            let n = name_len(i + 2);
            if s.get(i + 2 + n) != Some(&b'}') {
                return err(ErrorKind::Reserved, i);
            }
            parts.push(Part::Var(s[i + 2..i + 2 + n].to_vec()));
            Ok(i + 3 + n)
        }
        _ => err(ErrorKind::Reserved, i),
    }
}

/// A literal word up to the caret. A directory means file completion; otherwise
/// the caller supplies application names alongside the shell built-ins.
#[allow(
    dead_code,
    reason = "Only Term uses completion in the shared shell source"
)]
pub struct Completion {
    pub directory: Option<Vec<u8>>,
    prefix: Vec<u8>,
    quote: Option<u8>,
    after_dup: bool,
    numeric_redirect: bool,
}

#[allow(
    dead_code,
    reason = "Only Term uses completion in the shared shell source"
)]
impl Completion {
    pub fn at(line: &[u8], cursor: usize, cwd: &[u8]) -> Option<Self> {
        if line
            .get(cursor)
            .is_some_and(|c| !matches!(c, b' ' | b'|' | b'<' | b'>'))
        {
            return None;
        }
        // Let the lexer distinguish a reserved descriptor from a word boundary
        // or the interior of 2>, >>, 2>> or 2>&1.
        let lookahead = line.get(cursor) == Some(&b'>')
            || (line.get(cursor) == Some(&b'<')
                && line[..cursor].last().is_some_and(u8::is_ascii_digit));
        let before = line.get(..cursor + usize::from(lookahead))?;
        // Reuse the command lexer, including escaped blanks and pipeline separators.
        let mut quote = None;
        let mut numeric_redirect = false;
        let mut tokens = match lex(before) {
            Ok(mut tokens) if lookahead => {
                if !matches!(tokens.pop(), Some(Tok::Redir(_, at)) if at == cursor) {
                    return None;
                }
                tokens
            }
            // A reserved descriptor like 22> can still be an unfinished command
            // (22tool). Only accept it if the prefix itself lexes successfully.
            Err(e) if lookahead && e.kind == ErrorKind::FdNumber => {
                numeric_redirect = true;
                lex(&line[..cursor]).ok()?
            }
            Ok(tokens) => tokens,
            Err(e) if e.kind == ErrorKind::UnterminatedQuote && cursor == line.len() => {
                let q = *before.get(e.at)?;
                quote = Some(q);
                lex(&[before, &[q]].concat()).ok()?
            }
            Err(_) => return None,
        };
        // Unlike a redirect expecting a target, 2>&1 must end at a delimiter.
        let after_dup = matches!(tokens.last(), Some(Tok::Redir(Op::ErrToOut, at))
            if *at + b"2>&1".len() == cursor);
        let mut prefix = Vec::new();
        if matches!(tokens.last(), Some(Tok::Word(w)) if w.end >= cursor) {
            let Tok::Word(word) = tokens.pop()? else {
                return None;
            };
            for part in word.parts {
                let Part::Lit { bytes, .. } = part else {
                    return None;
                };
                prefix.extend(bytes);
            }
        } else {
            // A newly inserted numeric word can also become a descriptor.
            numeric_redirect = matches!(line.get(cursor), Some(b'<' | b'>'));
        }
        // Classify the completed tokens of this stage with the same assignment and
        // redirection rules as execution. An unfinished redirect still needs a file.
        if let Some(pipe) = tokens.iter().rposition(|t| matches!(t, Tok::Pipe(_))) {
            tokens.drain(..=pipe);
        }
        let command = match stage(tokens, 0, 1, cursor) {
            Ok(st) => st.words.is_empty(),
            Err(e) if e.kind == ErrorKind::MissingCommand => true,
            Err(e) if e.kind == ErrorKind::MissingTarget => false,
            Err(_) => return None,
        };
        let directory = if command {
            None
        } else if let Some(i) = prefix.iter().rposition(|&c| c == b'/') {
            let path = expand::join(cwd, &prefix[..=i]);
            prefix.drain(..=i);
            Some(path)
        } else {
            Some(cwd.to_vec())
        };
        Some(Self {
            directory,
            prefix,
            quote,
            after_dup,
            numeric_redirect,
        })
    }

    /// Borrow the names from one bounded listing. Avoid one guest allocation per entry.
    pub fn matches<'a>(
        &self,
        names: impl Iterator<Item = &'a [u8]>,
        room: usize,
    ) -> CompletionResult {
        let mut hits: Vec<_> = names
            .filter(|name| name.starts_with(&self.prefix))
            .collect();
        hits.sort_unstable();
        hits.dedup();
        match hits.as_slice() {
            [] => CompletionResult::Unchanged,
            [name] => {
                let mut suffix = Vec::new();
                if self.after_dup {
                    suffix.push(b' ');
                }
                for &c in &name[self.prefix.len()..] {
                    if c == b' ' && self.quote.is_none() {
                        suffix.push(b'\\');
                    }
                    suffix.push(c);
                }
                suffix.extend(self.quote);
                // Even an exact match needs a boundary so 223>out runs 223.
                if self.numeric_redirect && name.iter().all(u8::is_ascii_digit) {
                    suffix.push(b' ');
                }
                if suffix.len() > room || suffix.is_empty() {
                    return CompletionResult::Unchanged;
                }
                CompletionResult::Insert(suffix)
            }
            _ => CompletionResult::List(hits.join(&b'\n')),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "Only Term uses completion in the shared shell source"
)]
pub enum CompletionResult {
    Unchanged,
    Insert(Vec<u8>),
    List(Vec<u8>),
}

#[cfg(test)]
mod tests {
    use super::ErrorKind::*;
    use super::*;

    #[test]
    fn tab_candidates_and_boundaries() {
        use CompletionResult::*;
        let names = [b"cat".as_slice(), b"car", b"cat"];
        let command = Completion::at(b"  ca", 4, b"/t").unwrap();
        assert_eq!(command.directory, None);
        assert_eq!(
            command.matches(names.into_iter(), 4),
            List(b"car\ncat".to_vec())
        );
        let command = Completion::at(b"x | c arg", 5, b"/t").unwrap();
        assert_eq!(command.directory, None);
        assert_eq!(
            command.matches(expand::BUILTINS.into_iter(), 1),
            List(b"cd\nclear".to_vec())
        );
        assert_eq!(command.matches(names[..1].iter().copied(), 1), Unchanged);
        assert_eq!(
            command.matches(names[..1].iter().copied(), 2),
            Insert(b"at".to_vec())
        );
        assert_eq!(
            command.matches([b"other".as_slice()].into_iter(), 5),
            Unchanged
        );
        assert!(Completion::at(b"cat", 1, b"/").is_none());
        assert!(Completion::at(b"cat $x", 6, b"/").is_none());
    }

    #[test]
    fn tab_uses_the_command_position_of_the_current_stage() {
        for line in [
            "X=1 ar",
            ">out ar",
            "X=1 >out Y='a b' ar",
            "2>&1 ar",
            "cat f | X=1 2>err ar",
            "<in ar",
        ] {
            let word = Completion::at(line.as_bytes(), line.len(), b"/t/src").unwrap();
            assert_eq!(word.directory, None, "{line}");
            assert_eq!(
                word.matches([b"args".as_slice()].into_iter(), 2),
                CompletionResult::Insert(b"gs".to_vec()),
                "{line}"
            );
        }
        for line in [
            "args ar",
            "X=1 args ar",
            ">ar",
            "X=1 > ar",
            ">out args ar",
            "'X=1' ar",
        ] {
            let word = Completion::at(line.as_bytes(), line.len(), b"/t/src").unwrap();
            assert_eq!(
                word.directory.as_deref(),
                Some(b"/t/src".as_slice()),
                "{line}"
            );
        }
    }

    #[test]
    fn tab_never_splits_a_redirect() {
        for op in ["2>", ">>", "2>>", "2>&1"] {
            let target = if op == "2>&1" { "" } else { "err" };
            let line = alloc::format!("X=1 {op}{target} args hello");
            for offset in 1..op.len() {
                let cursor = "X=1 ".len() + offset;
                let hit = Completion::at(line.as_bytes(), cursor, b"/t")
                    .map(|word| word.matches([b"2tool".as_slice()].into_iter(), 32));
                assert_eq!(hit, None, "{line} at {cursor}");
            }
        }
    }

    #[test]
    fn tab_at_redirect_edges_and_literal_words() {
        for (line, before, file, suffix) in [
            ("2>er args", "2>er", true, "ror"),
            (">>er args", ">>er", true, "ror"),
            ("2>>err ar", "2>>err ar", false, "gs"),
            ("2>&1 ar", "2>&1 ar", false, "gs"),
            ("ar>>out", "ar", false, "gs"),
            ("22>out", "22", false, "tool"),
            ("args '2'>out", "args '2'", true, "tool"),
            ("args \\2>out", "args \\2", true, "tool"),
            ("args '2>>' er", "args '2>>' er", true, "ror"),
            ("args \">>\" er", "args \">>\" er", true, "ror"),
        ] {
            let word = Completion::at(line.as_bytes(), before.len(), b"/t").unwrap();
            assert_eq!(word.directory.is_some(), file, "{line}");
            let names = if file {
                [b"error".as_slice(), b"2tool"]
            } else {
                [b"args".as_slice(), b"22tool"]
            };
            assert_eq!(
                word.matches(names.into_iter(), 32),
                CompletionResult::Insert(suffix.as_bytes().to_vec()),
                "{line}"
            );
        }
    }

    #[test]
    fn tab_words_at_redirect_boundaries() {
        use CompletionResult::*;
        for (before, after, name, insert, expected) in [
            ("args 2>&1", "", "file", " file", "args 2>&1 file"),
            ("args 2>&1", ">out", "file", " file", "args 2>&1 file >out"),
            ("args 2>&1", ">out", "2", " 2 ", "args 2>&1 2 >out"),
            ("args 2>&1", " x", "a b", " a\\ b", "args 2>&1 'a b' x"),
            ("args 2>&1 ", "", "file", "file", "args 2>&1 file"),
            ("args 2>&1 f", "<in", "file", "ile", "args 2>&1 file <in"),
            ("args 2>", "<in", "file", "file", "args 2>file <in"),
            ("args >>", "", "file", "file", "args >>file"),
            ("args '2>&1'", "", "2>&1x", "x", "args '2>&1x'"),
        ] {
            let input = format!("{before}{after}");
            let word = Completion::at(input.as_bytes(), before.len(), b"/t").unwrap();
            assert_eq!(word.directory.as_deref(), Some(b"/t".as_slice()));
            let names = [name.as_bytes()];
            let Insert(bytes) = word.matches(names.into_iter(), insert.len()) else {
                panic!("no completion for {name} in {input}")
            };
            let line = format!("{before}{}{after}", core::str::from_utf8(&bytes).unwrap());
            assert_eq!(args(&line), args(expected));
            assert_eq!(redirs(&line), redirs(expected));
            assert_eq!(bytes, insert.as_bytes());
            assert_eq!(word.matches(names.into_iter(), insert.len() - 1), Unchanged);
            assert_eq!(word.matches(core::iter::empty(), 32), Unchanged);
            let other = format!("{name}x");
            assert_eq!(
                word.matches([other.as_bytes(), name.as_bytes()].into_iter(), 32),
                List(format!("{name}\n{other}").into_bytes())
            );
        }
    }

    #[test]
    fn tab_numeric_commands_round_trip_before_redirects() {
        use CompletionResult::*;
        for (redirect, op) in [(">out", Op::Out), (">>out", Op::Append), ("<out", Op::In)] {
            let input = format!("22{redirect}");
            let word = Completion::at(input.as_bytes(), 2, b"/t").unwrap();
            assert_eq!(word.directory, None);
            for name in ["223", "22"] {
                let names = [name.as_bytes()];
                let Insert(suffix) = word.matches(names.into_iter(), 32) else {
                    panic!("no completion for {name} in {input}")
                };
                let line = format!("22{}{redirect}", core::str::from_utf8(&suffix).unwrap());
                assert_eq!(args(&line), [name]);
                assert_eq!(redirs(&line), [(op, Some("out".to_string()))]);
                assert_eq!(word.matches(names.into_iter(), suffix.len() - 1), Unchanged);
            }
            assert_eq!(word.matches([b"3".as_slice()].into_iter(), 32), Unchanged);
            assert_eq!(
                word.matches([b"223".as_slice(), b"22"].into_iter(), 32),
                List(b"22\n223".to_vec())
            );
        }
    }

    #[test]
    fn tab_spaces_round_trip_through_lexer() {
        for input in ["cat a", "cat 'a b", "cat \"a", "cat a\\ b", "cat "] {
            let word = Completion::at(input.as_bytes(), input.len(), b"/t/src").unwrap();
            assert_eq!(word.directory.as_deref(), Some(b"/t/src".as_slice()));
            let CompletionResult::Insert(suffix) =
                word.matches([b"a b c".as_slice()].into_iter(), 32)
            else {
                panic!()
            };
            let line = [input.as_bytes(), &suffix].concat();
            assert_eq!(args(core::str::from_utf8(&line).unwrap()), ["cat", "a b c"]);
        }
        let word = Completion::at(b"cat ../a", 8, b"/t/src").unwrap();
        assert_eq!(word.directory.as_deref(), Some(b"/t".as_slice()));
    }
    use alloc::{
        format,
        string::{String, ToString},
    };

    fn lit(s: &str) -> Part {
        Part::Lit {
            bytes: s.as_bytes().to_vec(),
            quoted: false,
        }
    }

    fn q(s: &str) -> Part {
        Part::Lit {
            bytes: s.as_bytes().to_vec(),
            quoted: true,
        }
    }

    fn var(s: &str) -> Part {
        Part::Var(s.as_bytes().to_vec())
    }

    fn one(line: &[u8]) -> Stage {
        let mut st = parse(line).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(st.len(), 1);
        st.remove(0)
    }

    /// The argument list after quote removal, for lines without variable references.
    fn args(line: &str) -> Vec<String> {
        one(line.as_bytes()).words.iter().map(text).collect()
    }

    fn text(w: &Word) -> String {
        let mut out = Vec::new();
        for p in &w.parts {
            match p {
                Part::Lit { bytes, .. } => out.extend_from_slice(bytes),
                _ => panic!("variable in {w:?}"),
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn parts(line: &str) -> Vec<Vec<Part>> {
        one(line.as_bytes())
            .words
            .into_iter()
            .map(|w| w.parts)
            .collect()
    }

    fn fails(line: &[u8]) -> ErrorKind {
        match parse(line) {
            Ok(st) => panic!("{:?} parsed: {st:?}", String::from_utf8_lossy(line)),
            Err(e) => e.kind,
        }
    }

    /// Each redirection's operator and target text, in line order.
    type Redirs = Vec<(Op, Option<String>)>;

    fn redirs(line: &str) -> Redirs {
        one(line.as_bytes())
            .redirs
            .iter()
            .map(|r| (r.op, r.target.as_ref().map(text)))
            .collect()
    }

    #[test]
    fn words_quotes_escapes() {
        let cases: &[(&str, &[&str])] = &[
            ("p a b", &["p", "a", "b"]),
            (" \tp   a\tb  ", &["p", "a", "b"]),
            ("p a\\ b", &["p", "a b"]),
            ("p 'a b' \"c d\"", &["p", "a b", "c d"]),
            ("p a'b'\"c\"d", &["p", "abcd"]),
            ("p ''", &["p", ""]),
            ("p \"\" ''", &["p", "", ""]),
            ("p a''", &["p", "a"]),
            ("p 'it'\\''s'", &["p", "it's"]),
            ("p \"a\\\"b\"", &["p", "a\"b"]),
            ("p \"a\\nb\"", &["p", "a\\nb"]),
            ("p 'a\\nb'", &["p", "a\\nb"]),
            ("p a\\nb", &["p", "anb"]),
            ("p \"a\\\\b\"", &["p", "a\\b"]),
            (
                "p '$HOME' \\$HOME \"\\$HOME\"",
                &["p", "$HOME", "$HOME", "$HOME"],
            ),
            ("p {a,b} a#b a~ ]", &["p", "{a,b}", "a#b", "a~", "]"]),
            ("p '#' \\~ '['", &["p", "#", "~", "["]),
            (
                "p 'a;b' a\\&b \"(x)\" '`'",
                &["p", "a;b", "a&b", "(x)", "`"],
            ),
            ("p \"\\`\"", &["p", "`"]),
        ];
        for (line, want) in cases {
            assert_eq!(args(line), *want, "{line}");
        }
    }

    #[test]
    fn blank_lines_run_nothing() {
        for line in ["", " ", "\t \t"] {
            assert_eq!(parse(line.as_bytes()), Ok(Vec::new()), "{line:?}");
        }
    }

    #[test]
    fn empty_word_has_no_parts_but_exists() {
        let st = one(b"p '' \"\"");
        assert_eq!(st.words.len(), 3);
        assert!(st.words[1].parts.is_empty() && st.words[2].parts.is_empty());
        assert_eq!((st.words[1].start, st.words[1].end), (2, 4));
    }

    #[test]
    fn truncated_and_bad_bytes() {
        assert_eq!(fails(b"p \"abc"), UnterminatedQuote);
        assert_eq!(fails(b"p 'abc"), UnterminatedQuote);
        assert_eq!(fails(b"p \"abc\\\""), UnterminatedQuote);
        assert_eq!(fails(b"p abc\\"), TrailingBackslash);
        assert_eq!(fails(b"p a\x01b"), ControlByte);
        assert_eq!(fails(b"p a\x7fb"), ControlByte);
        assert_eq!(fails(b"p a\nb"), ControlByte);
        assert_eq!(fails(b"p a\x00b"), Nul);
        assert_eq!(fails(b"p 'a\x00b'"), Nul);
        assert_eq!(parse(b"p 'abc").unwrap_err().at, 2);
        let st = one(b"p 'a\x01b' \"\x1f\" \\\x02");
        assert_eq!(st.words[1].parts, vec![q("a\x01b")]);
        assert_eq!(st.words[2].parts, vec![q("\x1f")]);
        assert_eq!(st.words[3].parts, vec![q("\x02")]);
    }

    #[test]
    fn invalid_utf8_is_ordinary_bytes() {
        let st = one(b"p \xff\xfe '\xc3' \"\x80\"");
        let want = vec![
            vec![lit("p")],
            vec![Part::Lit {
                bytes: vec![0xff, 0xfe],
                quoted: false,
            }],
            vec![Part::Lit {
                bytes: vec![0xc3],
                quoted: true,
            }],
            vec![Part::Lit {
                bytes: vec![0x80],
                quoted: true,
            }],
        ];
        let got: Vec<_> = st.words.into_iter().map(|w| w.parts).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn quoting_is_kept_for_globs() {
        assert_eq!(parts("p *.txt")[1], vec![lit("*.txt")]);
        assert_eq!(
            parts("p star\\*.txt")[1],
            vec![lit("star"), q("*"), lit(".txt")]
        );
        assert_eq!(parts("p 'star*'.txt")[1], vec![q("star*"), lit(".txt")]);
        assert_eq!(parts("p \"a*\"*")[1], vec![q("a*"), lit("*")]);
        assert_eq!(parts("p '.'*")[1], vec![q("."), lit("*")]);
        assert_eq!(parts("p \"sp \"*")[1], vec![q("sp "), lit("*")]);
        // `**` is reserved only as two adjacent unquoted stars.
        assert_eq!(parts("p *\\*")[1], vec![lit("*"), q("*")]);
        assert_eq!(parts("p *'*'")[1], vec![lit("*"), q("*")]);
        assert_eq!(parts("p *$X*")[1], vec![lit("*"), var("X"), lit("*")]);
    }

    #[test]
    fn variable_references() {
        assert_eq!(
            parts("p \"$HOME/x\" $HOME/x ${HOME}x $?"),
            vec![
                vec![lit("p")],
                vec![var("HOME"), q("/x")],
                vec![var("HOME"), lit("/x")],
                vec![var("HOME"), lit("x")],
                vec![Part::Status],
            ]
        );
        assert_eq!(
            parts("p $HOMEx $_a1")[1..],
            [vec![var("HOMEx")], vec![var("_a1")]]
        );
        assert_eq!(parts("p \"$E\" $E")[1..], [vec![var("E")], vec![var("E")]]);
        assert_eq!(parts("p a$?b")[1], vec![lit("a"), Part::Status, lit("b")]);
    }

    #[test]
    fn reserved_syntax() {
        for line in [
            "p $1",
            "p $$",
            "p $",
            "p $(x)",
            "p `x`",
            "p \"`x`\"",
            "p ${HOME:-x}",
            "p ${HOME",
            "p ${}",
            "p ${1}",
            "p \"$\"",
            "p $@",
            "p $'x'",
            "p ; q",
            "p & q",
            "p && q",
            "(p)",
            "p a;b",
            "#c",
            "p #c",
            "p ~",
            "p ~/x",
            "p >#f",
            "p **",
            "p a**b",
            "p [ab].txt",
            "p a]b[",
            "p >&2",
            "p <&0",
            "p <<x",
            "p <>f",
            "p >|f",
            "p 2>|f",
            "p 2>&2",
            "p &>f",
        ] {
            assert_eq!(fails(line.as_bytes()), Reserved, "{line}");
        }
    }

    #[test]
    fn assignments() {
        let st = one(b"X=1 Y=$X p a");
        assert_eq!(st.assigns.len(), 2);
        assert_eq!(st.assigns[0].name, b"X");
        assert_eq!(st.assigns[0].value, vec![lit("1")]);
        assert_eq!(st.assigns[1].name, b"Y");
        assert_eq!(st.assigns[1].value, vec![var("X")]);
        assert_eq!(st.words.iter().map(text).collect::<Vec<_>>(), ["p", "a"]);

        let st = one(b"X=1 Y=2");
        assert_eq!((st.assigns.len(), st.words.len()), (2, 0));
        let st = one(b"X= Y='' Z=\"a b\"*");
        assert!(st.assigns[0].value.is_empty() && st.assigns[1].value.is_empty());
        assert_eq!(st.assigns[2].value, vec![q("a b"), lit("*")]);
        assert_eq!(one(b"X=*.txt p").assigns[0].value, vec![lit("*.txt")]);
        assert_eq!(one(b"X=a=b p").assigns[0].value, vec![lit("a=b")]);

        // Not assignments: quoted or escaped name, digit start, after the command.
        for (line, want) in [
            ("'X=1' p", vec!["X=1", "p"]),
            ("\\X=1 p", vec!["X=1", "p"]),
            ("X\\=1 p", vec!["X=1", "p"]),
            ("\"X\"=1 p", vec!["X=1", "p"]),
            ("1X=2 p", vec!["1X=2", "p"]),
            ("=1 p", vec!["=1", "p"]),
            ("p X=1", vec!["p", "X=1"]),
            ("p a X=1", vec!["p", "a", "X=1"]),
        ] {
            let st = one(line.as_bytes());
            assert!(st.assigns.is_empty(), "{line}");
            assert_eq!(
                st.words.iter().map(text).collect::<Vec<_>>(),
                want,
                "{line}"
            );
        }
        let st = one(b"$X=1 p");
        assert!(st.assigns.is_empty());
        assert_eq!(st.words[0].parts, vec![var("X"), lit("=1")]);

        // Redirections may sit between assignments; each stage has its own.
        let st = one(b"X=1 >f Y=2 p");
        assert_eq!(
            (st.assigns.len(), st.words.len(), st.redirs.len()),
            (2, 1, 1)
        );
        let st = parse(b"X=1 p | Y=2 q").unwrap();
        assert_eq!(st[0].assigns[0].name, b"X");
        assert_eq!(st[1].assigns[0].name, b"Y");

        assert_eq!(fails(b"X=1 | p"), MissingCommand);
        assert_eq!(fails(b"p | X=1"), MissingCommand);
        assert_eq!(fails(b"X=1 >f"), MissingCommand);
    }

    #[test]
    fn redirection_targets() {
        use Op::*;
        let f = |s: &str| Some(s.to_string());
        let cases: &[(&str, &[&str], Redirs)] = &[
            ("p >f a", &["p", "a"], vec![(Out, f("f"))]),
            ("p a > f", &["p", "a"], vec![(Out, f("f"))]),
            ("p a2>f", &["p", "a2"], vec![(Out, f("f"))]),
            ("p 2 >f", &["p", "2"], vec![(Out, f("f"))]),
            ("p 2>f", &["p"], vec![(Err, f("f"))]),
            (
                "p >>f 2>>g",
                &["p"],
                vec![(Append, f("f")), (ErrAppend, f("g"))],
            ),
            ("p >f 2>&1", &["p"], vec![(Out, f("f")), (ErrToOut, None)]),
            ("p 2>&1 >f", &["p"], vec![(ErrToOut, None), (Out, f("f"))]),
            ("p 2>&1 a", &["p", "a"], vec![(ErrToOut, None)]),
            (
                "p >f 2>&1 a b",
                &["p", "a", "b"],
                vec![(Out, f("f")), (ErrToOut, None)],
            ),
            ("p 2>&1>f", &["p"], vec![(ErrToOut, None), (Out, f("f"))]),
            ("p 2>&1<f", &["p"], vec![(ErrToOut, None), (In, f("f"))]),
            ("p < a b", &["p", "b"], vec![(In, f("a"))]),
            ("p <in.txt", &["p"], vec![(In, f("in.txt"))]),
            ("p >2", &["p"], vec![(Out, f("2"))]),
            ("p >'2>&1'", &["p"], vec![(Out, f("2>&1"))]),
            ("p '2>&1' 2\\>f", &["p", "2>&1", "2>f"], vec![]),
            ("p a>f", &["p", "a"], vec![(Out, f("f"))]),
            ("p >'' ", &["p"], vec![(Out, f(""))]),
            ("p >*.txt", &["p"], vec![(Out, f("*.txt"))]),
            ("p 2>\"e f\"", &["p"], vec![(Err, f("e f"))]),
            ("p 12 a", &["p", "12", "a"], vec![]),
            ("p '1'>f", &["p", "1"], vec![(Out, f("f"))]),
        ];
        for (line, want_args, want_redirs) in cases {
            assert_eq!(args(line), *want_args, "{line}");
            assert_eq!(redirs(line), *want_redirs, "{line}");
        }
        // An empty or variable target stays a word; expansion rejects it if empty.
        assert_eq!(
            one(b"p >$E").redirs[0].target.as_ref().unwrap().parts,
            vec![var("E")]
        );
    }

    #[test]
    fn redirection_errors() {
        for (line, kind) in [
            ("p >", MissingTarget),
            ("p <", MissingTarget),
            ("p 2>", MissingTarget),
            ("p 2>>", MissingTarget),
            ("p >>", MissingTarget),
            ("p > 2>f", MissingTarget),
            ("p >2>&1", MissingTarget),
            ("p >2>f", MissingTarget),
            ("p > | q", MissingTarget),
            ("p >> >f", MissingTarget),
            ("p >>|f", MissingTarget),
            ("p >>>f", MissingTarget),
            ("p 2>&1x", BadDup),
            ("p 2>&12", BadDup),
            ("p 2>&1'x'", BadDup),
            ("p 1>f", FdNumber),
            ("p 0<f", FdNumber),
            ("p 3>f", FdNumber),
            ("p 22>f", FdNumber),
            ("p 2<f", FdNumber),
            (">f", MissingCommand),
            ("2>&1", MissingCommand),
            ("p >f >g", DuplicateStream),
            ("p >f >>g", DuplicateStream),
            ("p <a <b", DuplicateStream),
            ("p 2>&1 2>f", DuplicateStream),
            ("p 2>f 2>&1", DuplicateStream),
            ("p | q <f", PipeRedirect),
            ("p >f | q", PipeRedirect),
            ("p >>f | q", PipeRedirect),
            ("p | q <f | r", PipeRedirect),
        ] {
            assert_eq!(fails(line.as_bytes()), kind, "{line}");
        }
        assert_eq!(parse(b"p >f >g").unwrap_err().at, 5);
    }

    #[test]
    fn pipelines() {
        let st = parse(b"cat notes.txt | grep error | sort | uniq").unwrap();
        let got: Vec<Vec<String>> = st
            .iter()
            .map(|s| s.words.iter().map(text).collect())
            .collect();
        assert_eq!(
            got,
            [
                vec!["cat", "notes.txt"],
                vec!["grep", "error"],
                vec!["sort"],
                vec!["uniq"]
            ]
        );
        assert!(
            st.iter()
                .all(|s| s.redirs.is_empty() && s.assigns.is_empty())
        );

        let st = parse(b"p 2>&1 | q 2>e >f").unwrap();
        assert_eq!(st[0].redirs[0].op, Op::ErrToOut);
        assert_eq!(st[1].redirs.len(), 2);
        let st = parse(b"p <in | q|r").unwrap();
        assert_eq!(st.len(), 3);
        assert_eq!(st[0].redirs[0].op, Op::In);
        assert_eq!(parse(b"p '|' \\| q").unwrap().len(), 1);

        for (line, at) in [
            ("p |", 3),
            ("| p", 0),
            ("p | | q", 4),
            ("p || q", 3),
            ("|", 0),
        ] {
            assert_eq!(
                parse(line.as_bytes()),
                Err(Error::new(EmptyStage, at)),
                "{line}"
            );
        }
    }

    #[test]
    fn limits() {
        let mut line = vec![b'p', b' '];
        line.resize(MAX_LINE, b'a');
        assert_eq!(one(&line).words[1].end, MAX_LINE);
        line.push(b'a');
        assert_eq!(fails(&line), LineTooLong);
        // The length check comes first: a NUL beyond the limit is not reported.
        line.push(0);
        assert_eq!(fails(&line), LineTooLong);

        let stages = |n: usize| vec!["p"; n].join(" | ");
        assert_eq!(parse(stages(MAX_STAGES).as_bytes()).unwrap().len(), 8);
        assert_eq!(fails(stages(MAX_STAGES + 1).as_bytes()), TooManyStages);

        let words = |n: usize| vec!["a"; n].join(" ");
        assert_eq!(one(words(MAX_ARGS).as_bytes()).words.len(), 256);
        assert_eq!(fails(words(MAX_ARGS + 1).as_bytes()), TooManyArgs);
        // Assignments and redirections do not count as arguments.
        let line = format!("X=1 {} >f", words(MAX_ARGS));
        assert_eq!(one(line.as_bytes()).words.len(), 256);
        // Each stage has its own count.
        let line = format!("{} | {}", words(MAX_ARGS), words(MAX_ARGS));
        assert_eq!(parse(line.as_bytes()).unwrap().len(), 2);
    }
}
