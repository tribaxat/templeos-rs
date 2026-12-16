//! Phases 4 and 5 of the shell contract: variable substitution, globs, quote removal and
//! the limits, for the stages `parse` returns. Directory reads go through the caller's
//! `List`, so the rules run on the host against a fixture tree.

use super::{Error, ErrorKind, MAX_ARGS, Op, Part, Stage, Word};
use alloc::{collections::BTreeMap, format, vec, vec::Vec};

/// The shell's variables, also every command's environment.
pub type Vars = BTreeMap<Vec<u8>, Vec<u8>>;

/// The entries of the directory at an absolute, normalized path, each a name and whether it
/// is a directory, without `.` and `..`; `None` when the path names no directory. `glob`
/// counts every listing against `DIR_READS` as it returns, so the caller bounds one listing
/// (the shell application by its 64 KiB `dir_list` buffer, the kernel by the directory).
pub type List<'a> = &'a mut dyn FnMut(&[u8]) -> Option<Entries>;
/// Directory entries: each name, and whether it is a directory.
pub type Entries = Vec<(Vec<u8>, bool)>;

/// Bytes in one argument.
pub const ARG_MAX: usize = 4096;
/// Bytes of one command's arguments, one terminator each.
pub const ARGS_BYTES: usize = 64 << 10;
/// Results of one pattern.
pub const MATCHES_MAX: usize = 1024;
/// Directory entries one pattern may read.
pub const DIR_READS: usize = 16384;
/// Variables, name bytes, value bytes, and environment bytes (`NAME=value` and a
/// terminator each).
pub const VARS_MAX: usize = 128;
pub const NAME_MAX: usize = 64;
pub const VALUE_MAX: usize = 4096;
pub const ENV_BYTES: usize = 32 << 10;

/// Resolved inside the shell, also used by Term for command completion.
pub const BUILTINS: [&[u8]; 7] = [b"cd", b"clear", b"echo", b"help", b"kill", b"ps", b"unset"];

/// One expanded stage. `env` is the shell's variables with the stage's assignments applied:
/// the command's environment, or the shell's new variables for a line of assignments only.
#[derive(Debug, PartialEq, Eq)]
pub struct Cmd {
    pub env: Vars,
    pub args: Vec<Vec<u8>>,
    /// Each redirection and its target; `2>&1`'s target is empty.
    pub redirs: Vec<(Op, Vec<u8>)>,
}

/// What a word holds after substitution: each byte, and whether it may act as a glob
/// character (it came unquoted from the line).
type Text = Vec<(u8, bool)>;

/// Expands every stage, in order; the first error stops it, naming its stage. `status` is
/// `$?`, `cwd` the shell's absolute current directory.
pub fn expand(
    stages: &[Stage],
    vars: &Vars,
    status: u8,
    cwd: &[u8],
    list: List,
) -> Result<Vec<Cmd>, Error> {
    let mut cmds = Vec::new();
    for (k, st) in stages.iter().enumerate() {
        let x = Expander { vars, status, cwd };
        let cmd = x.stage(st, stages.len(), list).map_err(|mut e| {
            e.stage = k + 1;
            e
        })?;
        cmds.push(cmd);
    }
    Ok(cmds)
}

struct Expander<'a> {
    vars: &'a Vars,
    status: u8,
    cwd: &'a [u8],
}

impl Expander<'_> {
    fn stage(&self, st: &Stage, n: usize, list: List) -> Result<Cmd, Error> {
        let mut env = self.vars.clone();
        for a in &st.assigns {
            let limit = Error::new(ErrorKind::VarLimit, a.start).naming(&a.name);
            if a.name.len() > NAME_MAX {
                return Err(limit);
            }
            let value = subst(&a.value, &env, self.status, a.start, VALUE_MAX).map_err(|e| {
                if e.kind == ErrorKind::Unset {
                    e
                } else {
                    limit.clone()
                }
            })?;
            env.insert(a.name.clone(), plain(&value));
        }
        let env_bytes: usize = env.iter().map(|(n, v)| n.len() + v.len() + 2).sum();
        if env.len() > VARS_MAX || env_bytes > ENV_BYTES {
            let at = st.assigns.first().map_or(0, |a| a.start);
            return Err(Error::new(ErrorKind::VarLimit, at));
        }
        let at = st.words.first().map_or(0, |w| w.start);
        let mut args = Vec::new();
        for w in &st.words {
            args.extend(self.word(w, list)?);
            // Each word adds at most 1024 arguments: stop at the first that passes a limit.
            check_args(&args, at)?;
        }
        let mut redirs = Vec::new();
        for r in &st.redirs {
            let target = match &r.target {
                None => Vec::new(),
                Some(w) => {
                    let mut got = self.word(w, list)?;
                    let shown = &source(w)[..];
                    match (got.len(), got.first().map(Vec::len)) {
                        (1, Some(0)) => {
                            return Err(Error::new(ErrorKind::EmptyTarget, r.at).naming(shown));
                        }
                        (1, _) => got.remove(0),
                        _ => return Err(Error::new(ErrorKind::Ambiguous, r.at).naming(shown)),
                    }
                }
            };
            redirs.push((r.op, target));
        }
        if let Some(a) = args.first().filter(|a| BUILTINS.contains(&a.as_slice())) {
            if n > 1 {
                return Err(Error::new(ErrorKind::BuiltinInPipeline, at).naming(a));
            }
            if !st.assigns.is_empty() {
                return Err(Error::new(ErrorKind::AssignBuiltin, at).naming(a));
            }
        }
        Ok(Cmd { env, args, redirs })
    }

    /// One word: a pattern gives its sorted matches, anything else exactly one argument.
    fn word(&self, w: &Word, list: List) -> Result<Vec<Vec<u8>>, Error> {
        let text = subst(&w.parts, self.vars, self.status, w.start, ARG_MAX)?;
        if !text.iter().any(|&(c, g)| g && (c == b'*' || c == b'?')) {
            return Ok(vec![plain(&text)]);
        }
        glob(&text, self.cwd, list).map_err(|kind| Error::new(kind, w.start).naming(&plain(&text)))
    }
}

/// The source text of a word with its quotes removed and variables as `$NAME`, for a
/// diagnostic.
fn source(w: &Word) -> Vec<u8> {
    let mut out = Vec::new();
    for p in &w.parts {
        match p {
            Part::Lit { bytes, .. } => out.extend_from_slice(bytes),
            Part::Var(n) => out.extend_from_slice(&[b"$", &n[..]].concat()),
            Part::Status => out.extend_from_slice(b"$?"),
        }
    }
    out
}

fn check_args(args: &[Vec<u8>], at: usize) -> Result<(), Error> {
    let kind = if args.len() > MAX_ARGS {
        ErrorKind::TooManyArgs
    } else if args.iter().any(|a| a.len() > ARG_MAX) {
        ErrorKind::ArgTooLong
    } else if args.iter().map(|a| a.len() + 1).sum::<usize>() > ARGS_BYTES {
        ErrorKind::ArgBytes
    } else {
        return Ok(());
    };
    Err(Error::new(kind, at))
}

/// Substitutes the variables and `$?` of `parts`; `ArgTooLong` before the result would pass
/// `cap` bytes, so a long value repeated is never built.
fn subst(parts: &[Part], vars: &Vars, status: u8, at: usize, cap: usize) -> Result<Text, Error> {
    let mut out = Text::new();
    let num = format!("{status}");
    for p in parts {
        let (bytes, glob): (&[u8], bool) = match p {
            Part::Lit { bytes, quoted } => (bytes, !quoted),
            Part::Var(name) => (
                vars.get(name)
                    .ok_or_else(|| Error::new(ErrorKind::Unset, at).naming(name))?,
                false,
            ),
            Part::Status => (num.as_bytes(), false),
        };
        if out.len() + bytes.len() > cap {
            return Err(Error::new(ErrorKind::ArgTooLong, at));
        }
        out.extend(bytes.iter().map(|&c| (c, glob)));
    }
    Ok(out)
}

fn plain(t: &[(u8, bool)]) -> Vec<u8> {
    t.iter().map(|&(c, _)| c).collect()
}

/// `path` joined to the absolute directory `cwd` when relative, then normalized lexically:
/// empty and `.` components dropped, `..` removing the one before (and staying at `/`).
pub fn join(cwd: &[u8], path: &[u8]) -> Vec<u8> {
    let mut out = if path.first() == Some(&b'/') {
        Vec::from(&b"/"[..])
    } else {
        cwd.to_vec()
    };
    for c in path.split(|&c| c == b'/') {
        push(&mut out, c);
    }
    out
}

/// Appends one component to the normalized absolute path `p`.
fn push(p: &mut Vec<u8>, c: &[u8]) {
    match c {
        b"" | b"." => {}
        b".." => {
            let cut = p.iter().rposition(|&c| c == b'/').unwrap_or(0);
            p.truncate(cut.max(1));
        }
        _ => {
            if p.last() != Some(&b'/') {
                p.push(b'/');
            }
            p.extend_from_slice(c);
        }
    }
}

/// Contract "Globs": the pattern's components left to right, each one with glob
/// characters matched against the directory reached so far.
fn glob(pat: &[(u8, bool)], cwd: &[u8], list: List) -> Result<Vec<Vec<u8>>, ErrorKind> {
    let comps: Vec<&[(u8, bool)]> = pat.split(|&(c, _)| c == b'/').collect();
    let start = if pat.first().map(|p| p.0) == Some(b'/') {
        Vec::from(&b"/"[..])
    } else {
        cwd.to_vec()
    };
    // Each candidate: the text shown (the pattern's literal prefix kept) and its real path.
    let mut cands: Vec<(Vec<u8>, Vec<u8>)> = vec![(Vec::new(), start)];
    let mut globbed = false;
    let mut reads = 0;
    for (i, comp) in comps.iter().enumerate() {
        let more = i + 1 < comps.len(); // a later component needs a directory here
        let lit = plain(comp);
        let meta = comp.iter().any(|&(c, g)| g && (c == b'*' || c == b'?'));
        let mut next = Vec::new();
        for (shown, real) in cands {
            let mut shown = shown;
            if i > 0 {
                shown.push(b'/');
            }
            if !meta {
                // A literal after a glob must exist; before one, a later read finds out.
                if globbed && !matches!(&lit[..], b"" | b"." | b"..") {
                    let entries = list(&real).unwrap_or_default();
                    reads += entries.len();
                    if reads > DIR_READS {
                        return Err(ErrorKind::DirLimit);
                    }
                    if !entries.iter().any(|(n, d)| *n == lit && (*d || !more)) {
                        continue;
                    }
                }
                shown.extend_from_slice(&lit);
                let mut real = real;
                push(&mut real, &lit);
                next.push((shown, real));
                continue;
            }
            let entries = list(&real).unwrap_or_default();
            reads += entries.len();
            if reads > DIR_READS {
                return Err(ErrorKind::DirLimit);
            }
            for (name, dir) in entries {
                let hidden = name.first() == Some(&b'.');
                if (hidden && lit.first() != Some(&b'.'))
                    || name == b"."
                    || name == b".."
                    || (more && !dir)
                    || !matches(comp, &name)
                {
                    continue;
                }
                let mut s = shown.clone();
                s.extend_from_slice(&name);
                let mut r = real.clone();
                push(&mut r, &name);
                next.push((s, r));
            }
        }
        globbed |= meta;
        cands = next;
    }
    let mut out: Vec<Vec<u8>> = cands.into_iter().map(|(s, _)| s).collect();
    match out.len() {
        0 => Err(ErrorKind::Unmatched),
        n if n > MATCHES_MAX => Err(ErrorKind::TooManyMatches),
        _ => {
            out.sort();
            Ok(out)
        }
    }
}

/// `*` any run of bytes, `?` one byte, everything else itself; the whole name must match.
/// A byte whose flag is false is literal. AD10's `find -name` uses it too.
pub fn matches(p: &[(u8, bool)], n: &[u8]) -> bool {
    let (mut i, mut j) = (0, 0);
    let mut back = None; // after the last `*`: its pattern index and the name index it took
    while j < n.len() {
        match p.get(i) {
            Some(&(b'*', true)) => {
                back = Some((i + 1, j));
                i += 1;
            }
            Some(&(c, g)) if (g && c == b'?') || c == n[j] => {
                i += 1;
                j += 1;
            }
            _ => match back {
                Some((bi, bj)) => {
                    back = Some((bi, bj + 1));
                    i = bi;
                    j = bj + 1;
                }
                None => return false,
            },
        }
    }
    p[i..].iter().all(|&p| p == (b'*', true))
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::ErrorKind::*;
    use super::*;
    use alloc::{string::String, vec};

    /// The glob fixture of the contract: `/w` and its two directories.
    fn fixture(path: &[u8]) -> Option<Vec<(Vec<u8>, bool)>> {
        let e = |n: &str, d: bool| (n.as_bytes().to_vec(), d);
        Some(match path {
            b"/" => vec![e("w", true), e("home", true)],
            b"/w" => vec![
                e("sub", true),
                e("b.txt", false),
                e("a.txt", false),
                e(".hidden.txt", false),
                e("sp ace.txt", false),
                e("star*.txt", false),
                e("dir2", true),
            ],
            b"/w/sub" => vec![e("c.txt", false), e(".d.txt", false)],
            b"/w/dir2" | b"/home" => vec![],
            _ => return None,
        })
    }

    fn vars() -> Vars {
        let mut v = Vars::new();
        for (n, x) in [("HOME", "/home"), ("E", ""), ("V", "a b"), ("P", "*.txt")] {
            v.insert(n.as_bytes().to_vec(), x.as_bytes().to_vec());
        }
        v
    }

    fn run(line: &str) -> Result<Vec<Cmd>, ErrorKind> {
        let stages = parse(line.as_bytes()).map_err(|e| e.kind)?;
        expand(&stages, &vars(), 3, b"/w", &mut fixture).map_err(|e| e.kind)
    }

    fn strs(v: &[Vec<u8>]) -> Vec<String> {
        v.iter()
            .map(|a| String::from_utf8(a.clone()).unwrap())
            .collect()
    }

    fn args(line: &str) -> Vec<String> {
        let cmds = run(line).unwrap_or_else(|e| panic!("{line}: {e:?}"));
        assert_eq!(cmds.len(), 1, "{line}");
        strs(&cmds[0].args)
    }

    fn env(line: &str, name: &str) -> Option<String> {
        let cmds = run(line).unwrap();
        cmds[0]
            .env
            .get(name.as_bytes())
            .map(|v| String::from_utf8(v.clone()).unwrap())
    }

    #[test]
    fn variables() {
        for (line, want) in [
            (
                "p \"$HOME/x\" $HOME/x ${HOME}x",
                &["p", "/home/x", "/home/x", "/homex"][..],
            ),
            ("p $V", &["p", "a b"]),
            ("p $E", &["p", ""]),
            ("p \"$E\"", &["p", ""]),
            ("p $P", &["p", "*.txt"]),
            ("p $?", &["p", "3"]),
            ("p a$?b", &["p", "a3b"]),
            ("p X=1", &["p", "X=1"]),
            ("$E a", &["", "a"]),
        ] {
            assert_eq!(args(line), want, "{line}");
        }
        assert_eq!(run("p $UNSET").unwrap_err(), Unset);
        assert_eq!(run("p $HOMEx").unwrap_err(), Unset);
    }

    #[test]
    fn assignments() {
        assert_eq!(env("X=1", "X").as_deref(), Some("1"));
        assert_eq!(env("X=1 Y=$X", "Y").as_deref(), Some("1"));
        assert_eq!(env("X=1 Y=$HOME", "Y").as_deref(), Some("/home"));
        assert_eq!(env("X=*.txt p", "X").as_deref(), Some("*.txt"));
        assert_eq!(env("X=1 Y=$X p", "Y").as_deref(), Some("1"));
        assert_eq!(args("X=1 p"), ["p"]);
        assert_eq!(run("X=1 p $X").unwrap_err(), Unset);
        assert_eq!(run("X=f p >$X").unwrap_err(), Unset);
        assert_eq!(run("X=1 Y=$UNSET").unwrap_err(), Unset);
        // Arguments see the shell's value, the command the stage's.
        let cmds = run("V=new p $V").unwrap();
        assert_eq!(strs(&cmds[0].args), ["p", "a b"]);
        assert_eq!(cmds[0].env[&b"V"[..]], b"new");
        let cmds = run("X=1 p | q").unwrap();
        assert!(cmds[0].env.contains_key(&b"X"[..]) && !cmds[1].env.contains_key(&b"X"[..]));
        assert_eq!(run("HOME=/x cd").unwrap_err(), AssignBuiltin);
        assert_eq!(run("X=1 unset Y").unwrap_err(), AssignBuiltin);
        assert_eq!(run("cd /w | p").unwrap_err(), BuiltinInPipeline);
        assert_eq!(run("p | unset X").unwrap_err(), BuiltinInPipeline);
        for name in ["echo", "clear", "ps", "kill"] {
            assert_eq!(run(&format!("X=1 {name}")).unwrap_err(), AssignBuiltin);
            assert_eq!(run(&format!("{name} | p")).unwrap_err(), BuiltinInPipeline);
        }
        assert_eq!(args("cd /w"), ["cd", "/w"]);
    }

    #[test]
    fn globs() {
        for (line, want) in [
            (
                "p *.txt",
                &["p", "a.txt", "b.txt", "sp ace.txt", "star*.txt"][..],
            ),
            (
                "p *",
                &[
                    "p",
                    "a.txt",
                    "b.txt",
                    "dir2",
                    "sp ace.txt",
                    "star*.txt",
                    "sub",
                ],
            ),
            ("p ?.txt", &["p", "a.txt", "b.txt"]),
            ("p .*", &["p", ".hidden.txt"]),
            ("p .h*", &["p", ".hidden.txt"]),
            ("p '.'*", &["p", ".hidden.txt"]),
            ("p sub/*", &["p", "sub/c.txt"]),
            ("p sub/.*", &["p", "sub/.d.txt"]),
            ("p */*.txt", &["p", "sub/c.txt"]),
            ("p */", &["p", "dir2/", "sub/"]),
            ("p ./a*", &["p", "./a.txt"]),
            ("p /w/?.txt", &["p", "/w/a.txt", "/w/b.txt"]),
            ("p ../w/b*", &["p", "../w/b.txt"]),
            ("p \"sp \"*", &["p", "sp ace.txt"]),
            ("p star\\*.txt", &["p", "star*.txt"]),
            ("p 'star*'.txt", &["p", "star*.txt"]),
            ("p \"*.txt\"", &["p", "*.txt"]),
            ("p missing.txt", &["p", "missing.txt"]),
            ("p '[ab].txt'", &["p", "[ab].txt"]),
            ("p */c.txt", &["p", "sub/c.txt"]),
            ("p /*/sub", &["p", "/w/sub"]),
            (
                "p a.txt *.txt",
                &["p", "a.txt", "a.txt", "b.txt", "sp ace.txt", "star*.txt"],
            ),
        ] {
            assert_eq!(args(line), want, "{line}");
        }
        for line in [
            "p \"a*\"*",
            "p *.md",
            "p dir2/*",
            "p a.txt *.md",
            "p */x.txt",
            "p a.txt/*",
            "p nowhere/*",
        ] {
            assert_eq!(run(line).unwrap_err(), Unmatched, "{line}");
        }
        assert_eq!(run("p **").unwrap_err(), Reserved);
        assert_eq!(run("p [ab].txt").unwrap_err(), Reserved);
    }

    #[test]
    fn matching_is_complete() {
        let m = |p: &str, n: &str| {
            let p: Vec<(u8, bool)> = p.bytes().map(|c| (c, true)).collect();
            matches(&p, n.as_bytes())
        };
        // `WildMatch` gives 0 for the first two (klib/tests/ref/Str.txt).
        assert!(m("a*bc", "abcbc") && m("*ab", "abab"));
        assert!(!m("a*b", "a") && m("*", "") && m("a*", "a") && m("?", "x"));
        assert!(!m("?", "") && !m("a?c", "ac") && m("*a*b*", "xxaxxbxx"));
        assert!(!m("A*", "a"), "case sensitive");
        assert!(matches(&[(b'*', false)], b"*") && !matches(&[(b'*', false)], b"x"));
    }

    #[test]
    fn redirections() {
        let cmds = run("p >f 2>&1 a b").unwrap();
        assert_eq!(strs(&cmds[0].args), ["p", "a", "b"]);
        assert_eq!(
            cmds[0].redirs,
            [(Op::Out, b"f".to_vec()), (Op::ErrToOut, Vec::new())]
        );
        assert_eq!(run("p >a*").unwrap()[0].redirs[0].1, b"a.txt");
        assert_eq!(run("p >$HOME/o").unwrap()[0].redirs[0].1, b"/home/o");
        assert_eq!(run("p >*.txt").unwrap_err(), Ambiguous);
        assert_eq!(run("p >*.md").unwrap_err(), Unmatched);
        assert_eq!(run("p >''").unwrap_err(), EmptyTarget);
        assert_eq!(run("p >$E").unwrap_err(), EmptyTarget);
        assert_eq!(run("p >$V").unwrap()[0].redirs[0].1, b"a b");
    }

    #[test]
    fn paths() {
        assert_eq!(join(b"/w", b"sub"), b"/w/sub");
        assert_eq!(join(b"/w", b"../x/./y//"), b"/x/y");
        assert_eq!(join(b"/w", b"/a/../../.."), b"/");
        assert_eq!(join(b"/", b".."), b"/");
        assert_eq!(join(b"/a/b", b".."), b"/a");
        assert_eq!(join(b"/a", b""), b"/a");
    }

    /// `/` holding `n` files.
    fn big(n: usize) -> impl FnMut(&[u8]) -> Option<Entries> {
        move |p| {
            (p == b"/").then(|| {
                (0..n)
                    .map(|i| (alloc::format!("f{i}").into_bytes(), false))
                    .collect()
            })
        }
    }

    #[test]
    fn limits() {
        let line = |n: usize| alloc::format!("p{}", " a".repeat(n - 1));
        assert_eq!(args(&line(MAX_ARGS)).len(), 256);
        assert_eq!(run(&line(MAX_ARGS + 1)).unwrap_err(), TooManyArgs);
        // The parser counts words; expansion counts arguments.
        let stars = alloc::format!("p{}", " *".repeat(43));
        assert_eq!(run(&stars).unwrap_err(), TooManyArgs);
        let mut v = vars();
        v.insert(b"L".to_vec(), "y".repeat(ARG_MAX).into_bytes());
        let st = parse(b"p $L").unwrap();
        assert_eq!(
            expand(&st, &v, 0, b"/w", &mut fixture).unwrap()[0].args[1].len(),
            ARG_MAX
        );
        let st = parse(b"p $L$L").unwrap();
        assert_eq!(
            expand(&st, &v, 0, b"/w", &mut fixture).unwrap_err().kind,
            ArgTooLong
        );
        let st = parse(b"p $L $L $L $L $L $L $L $L $L $L $L $L $L $L $L $L").unwrap();
        assert_eq!(
            expand(&st, &v, 0, b"/w", &mut fixture).unwrap_err().kind,
            ArgBytes
        );
        let st = parse(b"X=$L$L p").unwrap();
        assert_eq!(
            expand(&st, &v, 0, b"/w", &mut fixture).unwrap_err().kind,
            VarLimit
        );
        for i in 0..VARS_MAX - 5 {
            v.insert(alloc::format!("V{i}").into_bytes(), Vec::new());
        }
        let st = parse(b"Z=1").unwrap();
        assert_eq!(
            expand(&st, &v, 0, b"/w", &mut fixture).unwrap_err().kind,
            VarLimit
        );
        v.remove(&b"V0"[..]);
        assert!(expand(&st, &v, 0, b"/w", &mut fixture).is_ok());
        // A directory of 1025 names matches too often; one of 16385 is read too far.
        let pat = [(b'*', true)];
        assert_eq!(glob(&pat, b"/", &mut big(1024)).unwrap().len(), 1024);
        assert_eq!(glob(&pat, b"/", &mut big(1025)), Err(TooManyMatches));
        assert_eq!(glob(&pat, b"/", &mut big(16385)), Err(DirLimit));
    }

    /// Expands `line` with only the variables `v`, in `/w` of the fixture.
    fn with(v: &[(&str, String)], line: &str) -> Result<Vec<Cmd>, Error> {
        let vars: Vars = v
            .iter()
            .map(|(n, x)| (n.as_bytes().to_vec(), x.clone().into_bytes()))
            .collect();
        expand(&parse(line.as_bytes())?, &vars, 0, b"/w", &mut fixture)
    }

    #[test]
    fn exact_limits() {
        let n64 = "N".repeat(NAME_MAX);
        assert!(with(&[], &alloc::format!("{n64}=1 p")).is_ok());
        let e = with(&[], &alloc::format!("{n64}N=1 p")).unwrap_err();
        assert_eq!((e.kind, e.detail.len()), (VarLimit, NAME_MAX + 1));
        // Seven variables of 4,099 bytes and one of 4,075 fill the 32 KiB exactly.
        let full: Vec<(&str, String)> = ["A", "B", "C", "D", "E", "F", "G"]
            .into_iter()
            .map(|n| (n, "v".repeat(VALUE_MAX)))
            .chain([("H", "v".repeat(4072))])
            .collect();
        assert!(with(&full, "p").is_ok());
        assert_eq!(with(&full, "I= p").unwrap_err().kind, VarLimit);
        // `p`, 15 arguments of 4,096 bytes and one of 4,078: 65,536 bytes with terminators.
        let v = [("M", "y".repeat(ARG_MAX)), ("N", "z".repeat(4078))];
        let line = alloc::format!("p{} $N", " $M".repeat(15));
        assert!(with(&v, &line).is_ok());
        let over = [("M", "y".repeat(ARG_MAX)), ("N", "z".repeat(4079))];
        assert_eq!(with(&over, &line).unwrap_err().kind, ArgBytes);
        // A long value repeated stops at the first byte past 4,096, not after the whole word.
        let line = alloc::format!("p {}", "$M".repeat(2000));
        assert_eq!(with(&v, &line).unwrap_err().kind, ArgTooLong);
    }

    #[test]
    fn diagnostics_name_what_failed() {
        let e = run_err("p $NOPE");
        assert_eq!((e.kind, &e.detail[..], e.stage), (Unset, &b"NOPE"[..], 1));
        let e = run_err("p | p *.md");
        assert_eq!(
            (e.kind, &e.detail[..], e.stage),
            (Unmatched, &b"*.md"[..], 2)
        );
        let e = run_err("p >*.txt");
        assert_eq!((e.kind, &e.detail[..]), (Ambiguous, &b"*.txt"[..]));
        let e = run_err("p >$E");
        assert_eq!((e.kind, &e.detail[..]), (EmptyTarget, &b"$E"[..]));
        assert_eq!(run_err("cd /w | p").detail, b"cd");
        assert_eq!(Unset.message(), "unset variable");
        assert_eq!(
            DirLimit.message(),
            "pattern reads more than 16384 directory entries"
        );
    }

    fn run_err(line: &str) -> Error {
        let st = parse(line.as_bytes()).unwrap();
        expand(&st, &vars(), 0, b"/w", &mut fixture).unwrap_err()
    }

    #[test]
    fn reads_stop_at_the_bound() {
        // `/*/x`: 20 directories of 1,000 entries each; the literal `x` reads each one.
        let mut read = 0;
        let mut many = |p: &[u8]| {
            let n = if p == b"/" { 20 } else { 1000 };
            read += n;
            Some(
                (0..n)
                    .map(|i| (alloc::format!("d{i}").into_bytes(), true))
                    .collect(),
            )
        };
        let pat: Vec<(u8, bool)> = b"/*/x".iter().map(|&c| (c, c == b'*')).collect();
        assert_eq!(glob(&pat, b"/", &mut many), Err(DirLimit));
        assert!(read <= DIR_READS + 1000, "{read} entries read");
    }

    #[test]
    fn pathological_pattern() {
        let p: Vec<(u8, bool)> = "a*"
            .repeat(30)
            .bytes()
            .chain(*b"b")
            .map(|c| (c, true))
            .collect();
        assert!(!matches(&p, "a".repeat(4000).as_bytes()));
        assert!(matches(
            &p,
            alloc::format!("{}b", "a".repeat(4000)).as_bytes()
        ));
    }
}
