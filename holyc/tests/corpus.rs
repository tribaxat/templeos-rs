//! Runs the front end over every HolyC file from the ISO (`extracted/TempleOS`).
use holyc::lex::{Lexer, Tok};
use holyc::prs::Prs;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn visit(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            visit(&p, f);
        } else if p.extension().is_some_and(|x| x == "HC" || x == "HH") {
            f(&p);
        }
    }
}

fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted/TempleOS");
    if root.exists() {
        return Some(root);
    }
    eprintln!(
        "skipped: {} is missing; run tools/scripts/redsea_extract.py",
        root.display()
    );
    None
}

/// The absolute TempleOS names of all `.HC` and `.HH` files.
fn names(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    visit(root, &mut |p| {
        let rel = p
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        out.push(format!("/{rel}"));
    });
    out
}

/// The nearest `Load.HC` in a directory above the file's own, other than the file.
fn load_above(root: &Path, name: &str) -> Option<String> {
    let mut dir = Path::new(name).parent()?.parent();
    while let Some(d) = dir {
        let load = d.join("Load.HC");
        if root.join(load.strip_prefix("/").ok()?).exists() {
            return Some(load.to_string_lossy().replace('\\', "/"));
        }
        dir = d.parent();
    }
    None
}

/// Records the files `p` has read to their end, by their name in the extracted tree.
fn drain(done: &mut BTreeSet<String>, p: &mut Prs) {
    done.extend(
        p.lex
            .done
            .drain(..)
            .map(|n| n.trim_end_matches(".Z").to_string()),
    );
}

/// A parser that reads from the extracted tree. Files there are stored without `.Z`.
fn parser(root: &Path, aot: bool) -> Prs<'static> {
    let root = root.to_path_buf();
    let ops = std::fs::read(root.join("Compiler/OpCodes.DD")).unwrap();
    let mut p = Prs::new(
        Box::new(move |name: &str| {
            let name = name.strip_suffix(".Z").unwrap_or(name);
            std::fs::read(root.join(name.trim_start_matches('/'))).ok()
        }),
        aot,
    );
    p.syms.load_opcodes(&ops).unwrap();
    p
}

#[test]
fn every_source_file_lexes() {
    let Some(root) = root() else { return };
    let (mut files, mut tokens, mut ins) = (0, 0u64, 0);
    visit(&root, &mut |p| {
        let data = std::fs::read(p).unwrap();
        let src = holyc::source::split(&data).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let mut lexer = Lexer::new(src.text);
        loop {
            match lexer
                .lex()
                .unwrap_or_else(|e| panic!("{}:{}: {}", p.display(), e.line, e.msg))
            {
                Tok::Eof => break,
                Tok::InsBin(n) | Tok::InsBinSize(n) => {
                    // SpritePutExt.HC points at a record in another file with BP="file,num"
                    let found =
                        src.bins.iter().any(|b| b.num == n) || p.ends_with("SpritePutExt.HC");
                    assert!(found, "{}: no binary record {n}", p.display());
                    ins += 1;
                }
                _ => {}
            }
            tokens += 1;
        }
        files += 1;
    });
    println!("{files} files, {tokens} tokens, {ins} binary inserts");
    assert_eq!(files, 507); // 500 .HC and 7 .HH
    assert!(ins > 0);
}

/// Parses along the include chains the system uses: `Kernel.PRJ` and `Compiler.PRJ`
/// ahead of time, `StartOS.HC` for Adam, then every other file on top of Adam's
/// symbols, as programs are run from the command line. A file counts once it has been
/// read to its end without an error, on its own or through an `#include`.
/// Nonempty `[]` initialiser lists, which 5.03 rejects, are reported as rejected, not parsed;
/// the same declaration rule applies to every file, without filename exceptions.
#[test]
fn every_source_file_parses() {
    let Some(root) = root() else { return };
    let all = names(&root);
    let mut done = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut adam = parser(&root, false);
    for start in ["/Kernel/Kernel.PRJ", "/Compiler/Compiler.PRJ"] {
        let mut p = parser(&root, true);
        let r = p.file(start);
        drain(&mut done, &mut p);
        warnings.append(&mut p.warnings);
        if let Err(e) = r {
            panic!("{}:{}: {}", e.file, e.line, e.msg);
        }
        // Kernel/KMain.HC loads the compiler; Adam sees both modules' exports.
        for n in p.syms.exports() {
            adam.syms.add(n, holyc::sym::Sym::Export(0));
        }
    }
    if let Err(e) = adam.file("/StartOS.HC") {
        panic!("{}:{}: {}", e.file, e.line, e.msg);
    }
    drain(&mut done, &mut adam);
    let mut errors = BTreeMap::new();
    let mut rejected = BTreeMap::new();
    loop {
        let before = done.len();
        for name in &all {
            if done.contains(name) || rejected.contains_key(name) {
                continue;
            }
            adam.syms.push_layer();
            // Demo/AcctExample is a sample home directory: `~` names it, and its registry
            // is loaded at boot. Other files run inside their program, which the nearest
            // Load.HC above them loads (ToTheFront runs the files in AIs/ that way).
            let acct = name.starts_with("/Demo/AcctExample/");
            adam.home = if acct { "/Demo/AcctExample" } else { "/Home" }.into();
            let context = if acct {
                Some("/Demo/AcctExample/Registry.HC".to_string())
            } else {
                load_above(&root, name)
            };
            let r = match context {
                Some(c) => adam.file(&c).and_then(|_| adam.file(name)),
                None => adam.file(name),
            };
            match r {
                Ok(_) => {
                    errors.remove(name);
                }
                Err(e) => {
                    // 5.03 stops a nonempty `[]` list at its first element with "Missing ';'"
                    // (`[]` is a count of 0, PrsVar.HC:191-197 and :258-259).
                    // The statement is the text from the last ';' to the end of its line.
                    let empty_dim = std::fs::read(root.join(e.file.trim_start_matches('/')))
                        .is_ok_and(|t| {
                            let lines = t.split_inclusive(|&b| b == b'\n').take(e.line);
                            let text: Vec<u8> = lines
                                .flatten()
                                .copied()
                                .filter(|b| !b.is_ascii_whitespace())
                                .collect();
                            let stmt = text.rsplit(|&b| b == b';').next().unwrap_or_default();
                            stmt.windows(3).any(|w| w == b"[]=")
                        });
                    if e.msg == "Missing ';' at" && empty_dim {
                        rejected.insert(name.clone(), format!("{}:{}: {}", e.file, e.line, e.msg));
                    }
                    errors.insert(name.clone(), format!("{}:{}: {}", e.file, e.line, e.msg));
                    adam.reset();
                }
            }
            adam.syms.pop_layer();
            drain(&mut done, &mut adam);
        }
        if done.len() == before {
            break;
        }
    }
    let parsed = all.iter().filter(|n| done.contains(*n)).count();
    rejected.retain(|name, _| !done.contains(name));
    for (name, e) in &errors {
        if !done.contains(name) {
            println!("{name}: {e}");
        }
    }
    warnings.append(&mut adam.warnings);
    let mut kinds = BTreeMap::new();
    for w in &warnings {
        *kinds.entry(w.msg.as_str()).or_insert(0) += 1;
        if w.msg.starts_with("Assert") {
            println!("{}:{}: {}", w.file, w.line, w.msg);
        }
    }
    println!("warnings: {kinds:?}");
    println!(
        "{parsed} of {} files parsed; {} rejected initialized unsized arrays",
        all.len(),
        rejected.len()
    );
    assert!(
        !kinds.contains_key("Assert Failed "),
        "a class layout or constant is wrong"
    );
    assert_eq!(parsed + rejected.len(), 507);
    assert_eq!((parsed, rejected.len()), (506, 1));
    // Pins which file the 5.03 rule rejects, so a swap of failures cannot keep the counts.
    assert!(rejected.contains_key("/Demo/GlblVars.HC"), "{rejected:?}");
}
