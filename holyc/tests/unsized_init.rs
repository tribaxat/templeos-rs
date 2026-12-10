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
            // The 5.03 diagnostics (issue 175 probe of 2026-12-10): `[]` is a count of 0, so
            // a global, static or member list stops at its first element, a local parses
            // `g[]=` as an expression, and an argument fails at its `[`.
            for (source, expected) in [
                ("C g[]={{1},{2}};", "Missing ';' at"),
                ("U0 F() {static C g[]={{1},{2}};}", "Missing ';' at"),
                ("U0 F() {C g[]={{1},{2}};}", "Missing expression at "),
                ("I64 g[]={1,2};", "Missing ';' at"),
                ("U0 F() {static I64 g[]={1,2};}", "Missing ';' at"),
                ("U0 F() {I64 g[]={1,2};}", "Missing expression at "),
                ("U0 F() {I64 g[]={};}", "Missing expression at "),
                ("U0 F() {U8 g[]=\"abc\";}", "Missing expression at "),
                ("class M {I64 a[]={1,2};};", "Missing ';' at"),
                ("U0 F(I64 a[]={1}) {}", "No arrays in fun args at "),
            ] {
                // A rejected declaration must never reach storage allocation,
                // executable code emission or a call that could perform stores.
                back.host.alloc = |_, _| panic!("allocated for rejected declaration");
                back.host.call = |_| panic!("executed rejected declaration");
                p.syms.push_layer();
                let error = p.text("/Reject.HC", source.as_bytes()).unwrap_err();
                assert_eq!(error.msg, expected, "{source}");
                assert_eq!((back.glbls.len(), back.statics.len(), back.funs.len()), counts);
                p.reset();
                p.syms.pop_layer();
            }
            // A zero count from `[0]`, an inner `[0]` or a size that evaluates to 0 reads no
            // element: 5.03 stops at the first one with "Missing ';'" (probe of 2026-12-08).
            back.host.alloc = alloc;
            back.host.call = call;
            p.text("/Zero.HC", b"I64 zn=0;").unwrap();
            let counts = (back.glbls.len(), back.statics.len(), back.funs.len());
            for source in [
                "I64 g[0]={1,2,3,4,5,6,7,8,9,10};",
                "I64 g[2][0]={{1,2},{3,4}};",
                "I64 g[0][2]={{1,2}};",
                "I64 g[zn]={1,2};",
                "U0 F() {static I64 s[0]={1,2};}",
                "U0 F() {I64 l[0]={1,2};}",
                "U0 F() {I64 l[0]={};}",
            ] {
                // `[zn]` runs its size expression; only the published counts guard it.
                (back.host.alloc, back.host.call) = (alloc, call);
                if !source.contains("zn") {
                    back.host.alloc = |_, _| panic!("allocated for rejected declaration");
                    back.host.call = |_| panic!("executed rejected declaration");
                }
                p.syms.push_layer();
                let error = p.text("/Reject.HC", source.as_bytes()).unwrap_err();
                // The same diagnostics as 5.03: locals do not take a brace list at all.
                let expected = if source.contains("{I64 l") {
                    "Missing expression at "
                } else {
                    "Missing ';' at"
                };
                assert_eq!(error.msg, expected, "{source}");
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

            // A local array's initialiser is the expression `l[count]=...`: it stores one
            // element past the array, here into the guard `g` declared before it. 5.03
            // printed these values (issue 175 probe of 2026-12-10).
            let (output, errors) = host::run(
                &mut p,
                "/LocalInit.HC",
                b"I64 L0() {I64 noreg g=0x1100; U8 l[0]=0x22; return g;} \
                  I64 L1() {I64 noreg g=0x1100; U8 l[4]=0x33; return g;} \
                  I64 L2() {I64 noreg g=-1; U8 l[0]=\"abc\"; return g!=-1;} \
                  I64 L3() {I64 noreg g=-1; U8 l[4]=\"abc\"; return g!=-1;} \
                  I64 L4() {I64 noreg g=0x1100; U8 l[2][3]=0x44; return g;} \
                  \"%d %d %d %d %d\\n\",L0,L1,L2,L3,L4;",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(output, b"4386 4403 1 1 17408\n");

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

            // Explicit and computed zero counts accepted by 5.03: empty lists and byte
            // strings, no stores. A sized byte string is cut to its array's size.
            let globals = back.glbls.clone();
            let statics = back.statics.clone();
            let (output, errors) = host::run(
                &mut p,
                "/ZeroCounts.HC",
                b"I64 z0[0]={}; I64 z1[2][0]={{},{}}; U8 z2[2][0]={\"longer than eight\",\"bytes\"}; U8 z3[0]=\"longer than eight bytes\"; I64 z4[zn]={}; U8 z5[100][0]=\"a string longer than the eight-byte minimum\"; U8 cut[2]=\"abcdefghijkl\"; I64 Zero() {static U8 s[0]=\"also longer than eight\"; static I64 e[0]={}; return sizeof(s)+sizeof(e);} \"%d %d %d %d %d %d %d %d\\n\",sizeof(z0),sizeof(z1),sizeof(z2),sizeof(z3),sizeof(z4),sizeof(z5),Zero,sizeof(cut);",
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(output, b"0 0 0 0 0 0 0 2\n");
            let fresh: Vec<_> = back.glbls.iter()
                .filter(|(id, _)| !globals.contains_key(id)).map(|(_, a)| *a)
                .chain(back.statics.iter().filter(|(id, _)| !statics.contains_key(id)).map(|(_, a)| *a))
                .collect();
            assert_eq!(fresh.len(), 9);
            for address in fresh {
                // SAFETY: as above, every block has at least eight physical bytes.
                let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, 8) };
                if bytes[..2] == *b"ab" {
                    assert_eq!(&bytes[2..], &[0xa5; 6], "sized string wrote past its array");
                } else {
                    assert_eq!(bytes, &[0xa5; 8], "zero-count initializer wrote storage");
                }
            }
            back.host.alloc = alloc;
        })
        .unwrap()
        .join()
        .unwrap();
}
