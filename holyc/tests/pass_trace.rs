//! `PassTrace` (Compiler/CMisc.HC:50) on the back end: which statements are traced, what
//! `Gen::trace` prints for which bits, and that tracing ends with the compile (decision I64).
#![cfg(all(windows, target_arch = "x86_64"))]
mod host;

#[test]
fn pass_trace_lists_traced_code() {
    let Some(root) = host::root() else {
        eprintln!("skipped: extracted/TempleOS is missing");
        return;
    };
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut p = host::system(&root);
            // Bit 0 lists no machine code: only `Fun:` and the register variables, when
            // the function is compiled. `PassTrace` returns the old value.
            let (out, errors) = host::run(
                &mut p,
                "/Trace1.HC",
                b"I64 F(I64 n)\n{\n  I64 i,s=0;\n  #exe {PassTrace(1);};\n  \
                  for (i=0;i<n;i++) s+=i;\n  #exe {\"%d\\n\",PassTrace(0);};\n  return s;\n}\n\
                  \"%d\\n\",F(5);\n",
            );
            assert!(errors.is_empty(), "{errors:?}");
            let out = String::from_utf8_lossy(&out).into_owned();
            assert_eq!(
                out,
                "1\nFun:F\n\
                 Reg RSI Var \"i              \" FFFFFFFFFFFFFFF8[RBP]\n\
                 Reg RDI Var \"s              \" FFFFFFFFFFFFFFF0[RBP]\n\
                 Reg R10 Var \"n              \" 0000000000000010[RBP]\n10\n"
            );

            // Bit 10: pass 10's header, then one block for the traced top-level
            // statement (the second `#exe{}`) and one for the traced `for`.
            let (out, errors) = host::run(
                &mut p,
                "/Trace10.HC",
                b"I64 G(I64 n)\n{\n  I64 i,s=0;\n  #exe {PassTrace(0x400);};\n  \
                  for (i=0;i<n;i++) s+=i;\n  #exe {PassTrace(0);};\n  return s;\n}\n\
                  \"%d\\n\",G(5);\n",
            );
            assert!(errors.is_empty(), "{errors:?}");
            let out = String::from_utf8_lossy(&out).into_owned();
            assert_eq!(out.matches("$IV,1$Pass 10:$IV,0$\n").count(), 2);
            assert_eq!(out.matches("$FG,4$$HL,1$").count(), 2);
            assert_eq!(out.matches("Fun:G\n").count(), 1);
            assert!(out.ends_with("$HL,0$$FG$10\n"), "{out}");

            // A compile that leaves `PassTrace` on does not trace the next compile.
            let (out, errors) = host::run(
                &mut p,
                "/On.HC",
                b"#exe {PassTrace(0x400);};\nI64 H() {I64 i=2; return i*i;}\n",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert!(String::from_utf8_lossy(&out).contains("Fun:H"));
            let (out, errors) = host::run(
                &mut p,
                "/After.HC",
                b"I64 K() {I64 i=3; return i*i;}\n\"%d\\n\",K;\n",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(out, b"9\n");
        })
        .unwrap()
        .join()
        .unwrap();
}
