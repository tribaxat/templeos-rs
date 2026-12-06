//! Runs the front end over every HolyC file from the ISO (`extracted/TempleOS`).
use holyc::lex::{Lexer, Tok};
use std::path::Path;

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

#[test]
fn every_source_file_lexes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted/TempleOS");
    if !root.exists() {
        eprintln!(
            "skipped: {} is missing; run tools/scripts/redsea_extract.py",
            root.display()
        );
        return;
    }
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
