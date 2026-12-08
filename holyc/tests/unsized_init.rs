//! Reject unsupported declarations before the JIT allocates or executes writes.
#![cfg(all(windows, target_arch = "x86_64"))]
mod host;

type Alloc = fn(usize, bool) -> Option<u64>;
static ALLOC: std::sync::OnceLock<Alloc> = std::sync::OnceLock::new();

fn marked_alloc(size: usize, task: bool) -> Option<u64> {
    let address = ALLOC.get().unwrap()(size, task)?;
    // SAFETY: the host allocator returned a writable block of `size` bytes.
    unsafe { std::ptr::write_bytes(address as *mut u8, 0xa5, size) };
    Some(address)
}

#[test]
fn unsized_initializers_cannot_allocate_or_execute() {
    let Some(root) = host::root() else {
        eprintln!("skipped: extracted/TempleOS is missing");
        return;
    };
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut p = host::system(&root);
            p.text("/Type.HC", b"class C {I64 x;};").unwrap();
            let mut back = p.back.clone().unwrap();
            let (alloc, call) = (back.host.alloc, back.host.call);
            let counts = (back.glbls.len(), back.statics.len(), back.funs.len());
            for source in [
                "C g[]={{1},{2}};",
                "U0 F() {static C g[]={{1},{2}};}",
                "U0 F() {C g[]={{1},{2}};}",
                "I64 g[]={1,2};",
                "U0 F() {static I64 g[]={1,2};}",
                "U0 F() {I64 g[]={1,2};}",
                "U0 F() {U8 g[]=\"abc\";}",
            ] {
                // A rejected declaration must never reach storage allocation,
                // executable code emission or a call that could perform stores.
                back.host.alloc = |_, _| panic!("allocated for rejected declaration");
                back.host.call = |_| panic!("executed rejected declaration");
                p.syms.push_layer();
                let error = p.text("/Reject.HC", source.as_bytes()).unwrap_err();
                assert_eq!(error.msg, holyc::stmt::UNSIZED_INIT, "{source}");
                assert_eq!((back.glbls.len(), back.statics.len(), back.funs.len()), counts);
                p.reset();
                p.syms.pop_layer();
            }
            back.host.alloc = alloc;
            back.host.call = call;
            let (output, errors) = host::run(
                &mut p,
                "/Sized.HC",
                b"C g[2]={{10},{20}}; I64 F() {static C s[2]={{3},{9}}; I64 n=12; return s[1].x+n;} \"%d %d\\n\",g[1].x+F,sizeof(g);",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(output, b"41 16\n");

            ALLOC.set(alloc).unwrap();
            back.host.alloc = marked_alloc;
            let globals = back.glbls.clone();
            let statics = back.statics.clone();
            let (output, errors) = host::run(
                &mut p,
                "/EmptyStrings.HC",
                b"U8 empty[]=\"longer than the minimum allocation\"; C list[]={}; I64 nums[]={}; I64 Empty() {static U8 s[]=\"also longer than eight bytes\"; static C c[]={}; static I64 n[]={}; return sizeof(s)+sizeof(c)+sizeof(n);} \"%d %d %d %d\\n\",sizeof(empty),Empty,sizeof(list),sizeof(nums);",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(output, b"0 0 0 0\n");
            let addresses: Vec<_> = back.glbls.iter()
                .filter(|(id, _)| !globals.contains_key(id)).map(|(_, a)| *a)
                .chain(back.statics.iter().filter(|(id, _)| !statics.contains_key(id)).map(|(_, a)| *a))
                .collect();
            assert_eq!(addresses.len(), 6);
            for address in addresses {
                // SAFETY: globals/statics retain their host allocations; the backend
                // reserves at least eight physical bytes even for logical size zero.
                let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, 8) };
                assert_eq!(bytes, &[0xa5; 8], "zero-sized initializer wrote storage");
            }
            back.host.alloc = alloc;
        })
        .unwrap()
        .join()
        .unwrap();
}
