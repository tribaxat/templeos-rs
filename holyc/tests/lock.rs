//! `lock{}` forms the original compiles to invalid LOCK instructions (Demo/MultiCore/Lock.HC
//! warns of it), so the reference machine cannot print them: the value of a locked `++` or
//! `--` at the variable's width, and the operators `lock{}` refuses.
#![cfg(all(windows, target_arch = "x86_64"))]
mod host;

#[test]
fn locked_increments_and_refusals() {
    let Some(root) = host::root() else {
        eprintln!("skipped: extracted/TempleOS is missing");
        return;
    };
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut p = host::system(&root);
            let src = b"U8 u8=255;I16 i16=32767;U16 u16=0;I32 i32=-2147483648;\n\
                U0 Main() {I64 a,b,c,d;\n\
                lock {a=u8++;b=i16++;c=u16--;d=i32--;}\n\
                \"%d %d %d %d %d %d %d %d\\n\",a,u8,b,i16,c,u16,d,i32;\n\
                lock {a=++u8;b=--i16;}\n\
                \"%d %d %d %d\\n\",a,u8,b,i16;}\n\
                Main;";
            let (out, ended) = host::run(&mut p, "/Lock.HC", src);
            assert!(ended.is_empty(), "{ended:?}");
            assert_eq!(
                String::from_utf8_lossy(&out),
                "255 0 32767 -32768 0 65535 -2147483648 2147483647\n1 1 32767 32767\n"
            );
            for bad in [
                "I64 g;U0 F() {lock {g*=2;}}",
                "I64 g;U0 F() {lock {g<<=1;}}",
                "F64 f;U0 F() {lock {f++;}}",
                "F64 f;U0 F() {lock {f+=1;}}",
            ] {
                let (_, ended) = host::run(&mut p, "/Bad.HC", bad.as_bytes());
                assert!(
                    ended.iter().any(|e| e.contains("lock{}")),
                    "{bad}: {ended:?}"
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
