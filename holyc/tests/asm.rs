//! The assembler against the original: `tools/scripts/probes/AsmRef.HC` assembles a list of
//! snippets on the reference machine and prints their bytes (`tests/ref/Asm.txt`); the same
//! snippets are assembled here and compared byte for byte. `ERR` is a snippet the original rejects.
use holyc::ast::Stmt;
use holyc::prs::Prs;
use std::path::{Path, PathBuf};

fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted/TempleOS");
    root.join("Compiler/OpCodes.DD").exists().then_some(root)
}

fn parser(root: &Path) -> Prs<'static> {
    let mut p = Prs::new(Box::new(|_: &str| None), false);
    let ops = std::fs::read(root.join("Compiler/OpCodes.DD")).unwrap();
    p.syms.load_opcodes(&ops).unwrap();
    // The types of Kernel/KernelA.HH the probe names.
    let types = "U64i union U64 {U8i u8[8];}; I64i union I64 {I8i i8[8];}; \
                 I32i union I32 {I8i i8[4];};";
    p.text("/Types.HC", types.as_bytes()).unwrap();
    p
}

/// The bytes of one global `asm {}` block as the probe prints them, or the error.
fn assemble(p: &mut Prs, src: &str) -> Result<String, String> {
    match p.text("/Asm.HC", src.as_bytes()) {
        Ok(stmts) => {
            let code = stmts.iter().find_map(|s| match s {
                Stmt::Asm(b) => Some(&b.code),
                _ => None,
            });
            let code = code.unwrap();
            let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02X}")).collect::<String>();
            let n = code.len();
            Ok(if n > 40 {
                format!("{}..{}+{n}", hex(&code[..20]), hex(&code[n - 20..]))
            } else {
                hex(code)
            })
        }
        Err(e) => {
            p.reset();
            Err(e.msg)
        }
    }
}

#[test]
fn opcode_tables() {
    let Some(root) = root() else { return };
    let p = parser(&root);
    assert_eq!(p.syms.opcodes.len(), 325);
    let encodings: usize = p.syms.opcodes.iter().map(Vec::len).sum();
    assert_eq!(encodings, 924);
    assert!(
        p.syms
            .opcodes
            .iter()
            .flatten()
            .all(|i| i.arg1 != 255 && i.arg2 != 255)
    );
}

#[test]
fn reference_bytes() {
    let Some(root) = root() else {
        eprintln!("skipped: extracted/TempleOS is missing");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let probe = std::fs::read_to_string(dir.join("../tools/scripts/probes/AsmRef.HC")).unwrap();
    let want = std::fs::read_to_string(dir.join("tests/ref/Asm.txt")).unwrap();
    let snippets: Vec<String> = probe
        .lines()
        .filter_map(|l| l.strip_prefix("T(\"")?.strip_suffix("\");"))
        // Unescaped once: the original lexes the text twice, the lexer here once.
        .map(|s| s.replace("\\\"", "\"").replace("$$$$", "$$"))
        .collect();
    let want: Vec<&str> = want.split_whitespace().collect();
    assert_eq!(snippets.len(), want.len());
    let mut p = parser(&root);
    for class in probe.lines().filter(|l| l.starts_with("class ")) {
        p.text("/Class.HC", class.as_bytes()).unwrap();
    }
    let mut failed = 0;
    for (n, (s, w)) in snippets.iter().zip(&want).enumerate() {
        let got = assemble(&mut p, &format!("asm {{AR{n:04}A:: {s} AR{n:04}E::}}"));
        let line = format!("{n:04}|{}", got.as_deref().unwrap_or("ERR"));
        if line != *w {
            eprintln!("{s}: got {line} ({got:?}), want {w}");
            failed += 1;
        }
    }
    assert_eq!(failed, 0, "of {} snippets", snippets.len());
}

/// The two files of Adam with `asm {}` blocks assemble, after the headers and the
/// files `Adam/Gr/MakeGr.HC` includes before them, in its order.
#[test]
fn gr_files_assemble() {
    let Some(root) = root() else { return };
    let root2 = root.clone();
    let mut p = Prs::new(
        Box::new(move |name: &str| std::fs::read(root2.join(name.trim_start_matches('/'))).ok()),
        false,
    );
    p.syms
        .load_opcodes(&std::fs::read(root.join("Compiler/OpCodes.DD")).unwrap())
        .unwrap();
    let mut blocks = Vec::new();
    for f in [
        "/Kernel/KernelA.HH",
        "/Compiler/CompilerA.HH",
        "/Kernel/KernelB.HH",
        "/Kernel/KernelC.HH",
        "/Compiler/CompilerB.HH",
        "/Adam/Gr/GrInitA.HC",
        "/Adam/Gr/Gr.HH",
        "/Adam/Gr/GrExt.HC",
        "/Adam/Gr/GrGlbls.HC",
        "/Adam/Gr/GrTextBase.HC",
        "/Adam/Gr/GrAsm.HC",
    ] {
        let stmts = p
            .file(f)
            .unwrap_or_else(|e| panic!("{}:{}: {}", e.file, e.line, e.msg));
        if f.contains("Asm") || f.contains("TextBase") {
            for s in &stmts {
                if let Stmt::Asm(b) = s {
                    blocks.push((f, b.code.len()));
                }
            }
        }
    }
    println!("{blocks:?}");
    assert!(blocks.iter().any(|b| b.0.ends_with("GrAsm.HC") && b.1 > 0));
    assert!(
        blocks
            .iter()
            .any(|b| b.0.ends_with("GrTextBase.HC") && b.1 > 0)
    );
}

/// `LIST` prints each statement's bytes, then its lines behind the position they began
/// at, as the original's `AsmLineLst` does: a 4-byte field as one number, the bytes of
/// the last statement without their line. The reference machine prints the same shape for
/// `Demo/Asm/AsmAndC2.HC`, and printed exactly this for this block, `NOLIST` line included.
#[test]
fn list_prints_bytes_and_lines() {
    let Some(root) = root() else { return };
    let mut p = parser(&root);
    let src = "asm {\nLIST\n\tMOV\tRCX,R15\n@@05:\tPUSH\tRCX\n\n\tMOV\tRCX,0x12345678\n\tLOOP\t@@05\nNOLIST\n\tNOP\n}\n";
    let stmts = p.text("/Lst.HC", src.as_bytes()).unwrap();
    let b = stmts
        .iter()
        .find_map(|s| match s {
            Stmt::Asm(b) => Some(b),
            _ => None,
        })
        .unwrap();
    let want = format!(
        "49 8B CF {:15}00000000 \tMOV\tRCX,R15\n51 {:21}00000003 @@05:\tPUSH\tRCX\n{:24}00000003 \n\
         B9 12345678 {:12}00000004 \tMOV\tRCX,0x12345678\nE2 F8 {:18}00000009 \tLOOP\t@@05\n{:24}00000009 NOLIST\n",
        "", "", "", "", "", ""
    );
    assert_eq!(String::from_utf8_lossy(&b.lst), want);
}

/// Listed lines print as `DocPutLine` prints them: the tag text of each DolDoc command,
/// `$` doubled (issue #171). 5.03 printed exactly this for the block.
#[test]
fn list_prints_doldoc_tags() {
    let Some(root) = root() else { return };
    let mut p = parser(&root);
    let src = "asm {\nLIST\n\tNOP //U0 $LK,\"Snd\",A=\"MN:Snd\"$(I8 ona);\n\
               \tNOP //a$$b $FG,2$green$FG$ <$TX,\"q\\\"t\"$> <$TX,T=\"tt\"$>\n\
               \tNOP\t//tab\nNOLIST\n\tNOP\n}\n";
    let stmts = p.text("/LstDoc.HC", src.as_bytes()).unwrap();
    let b = stmts
        .iter()
        .find_map(|s| match s {
            Stmt::Asm(b) => Some(b),
            _ => None,
        })
        .unwrap();
    let want = format!(
        "90 {:21}00000000 \tNOP //U0 Snd(I8 ona);\n90 {:21}00000001 \tNOP //a$$$$b green <q\"t> <tt>\n\
         90 {:21}00000002 \tNOP\t//tab\n{:24}00000002 NOLIST\n",
        "", "", "", ""
    );
    assert_eq!(String::from_utf8_lossy(&b.lst), want);
}

/// A 4- or 8-byte field that reaches a 64 KiB boundary prints byte by byte, as 5.03's
/// `AOTStoreCodeU32` does: 5.03 printed exactly this for the block.
#[test]
fn list_splits_fields_at_64k() {
    let Some(root) = root() else { return };
    let mut p = parser(&root);
    let src = "asm {\nDU8 65532 DUP(0);\nLIST\nDU32 0x12345678;\nDU32 0x9ABCDEF0;\nDU64 0x1122334455667788;\nNOP\n}\n";
    let stmts = p.text("/Lst64.HC", src.as_bytes()).unwrap();
    let b = stmts
        .iter()
        .find_map(|s| match s {
            Stmt::Asm(b) => Some(b),
            _ => None,
        })
        .unwrap();
    let want = format!(
        "78 56 34 12 {:12}0000FFFC DU32 0x12345678;\n9ABCDEF0 {:15}00010000 DU32 0x9ABCDEF0;\n\
         1122334455667788 {:7}00010004 DU64 0x1122334455667788;\n{:24}00010004 NOP\n90 ",
        "", "", "", ""
    );
    assert_eq!(String::from_utf8_lossy(&b.lst), want);
}
