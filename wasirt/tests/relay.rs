//! The relay of `build`'s runtime output (`tools/apps/relay.rs`, #325 T7 findings 3 to 5, #454):
//! the project prefix, the cap, the cut of an endless line, a reader that does not take a line,
//! and lines that would pass for `build`'s own. It lives here because `wasirt` is AD17's host crate.
extern crate alloc;

#[path = "../../tools/apps/relay.rs"]
mod relay;

use relay::{RELAY_MAX, Relay};
use std::cell::RefCell;

thread_local! {
    /// What the reader took, the writes so far, and the writes it refuses (by their number).
    static READER: RefCell<(Vec<u8>, usize, Vec<usize>)> = RefCell::default();
}

fn out(l: &[u8]) -> bool {
    READER.with_borrow_mut(|(got, n, refuse)| {
        *n += 1;
        let took = !refuse.contains(n);
        if took {
            got.extend_from_slice(l);
        }
        took
    })
}

fn relay(refuse: &[usize]) -> Relay {
    READER.set((Vec::new(), 0, refuse.to_vec()));
    Relay::new(b"/p/".to_vec(), out)
}

fn got() -> String {
    READER.with_borrow(|r| String::from_utf8(r.0.clone()).unwrap())
}

#[test]
fn relays_lines_of_both_streams() {
    let mut r = relay(&[]);
    r.take(
        0,
        b"/p/main.rs:1:5: error[E0425]: x\nbuild built: p/App.ELF 1 bytes\nwasirt: rus",
    );
    r.take(1, b"err\n");
    r.take(
        0,
        b"tc.wasm: exit 1\n/p/build built: q\nrbuild Build location: Remote\npart",
    );
    r.flush();
    // The prefix is cut, a forged `build` or `rbuild` line is indented, also when the prefix came
    // before it, and the final partial line is shown.
    assert_eq!(
        got(),
        "main.rs:1:5: error[E0425]: x\n build built: p/App.ELF 1 bytes\nerr\nwasirt: rustc.wasm: exit 1\n build built: q\n rbuild Build location: Remote\npart\n"
    );
    assert_eq!(r.last, b"rustc.wasm: exit 1");
    assert_eq!(r.omitted, 0);
}

#[test]
fn counts_lines_the_reader_does_not_take() {
    // The second and fourth writes are refused; the lines after each are still relayed.
    let mut r = relay(&[2, 4]);
    r.take(0, b"a\n/p/bb\nc\ndd");
    r.flush();
    assert_eq!(got(), "a\nc\n");
    // `/p/bb` and its newline, and the final `dd`, which had none.
    assert_eq!(r.omitted, 6 + 2);
}

#[test]
fn stops_at_the_cap_and_cuts_an_endless_line() {
    let mut r = relay(&[]);
    let long = vec![b'x'; RELAY_MAX - 10];
    r.take(0, &[&long[..], b"\n", &[b'y'; 20], b"\nz\n"].concat());
    // The 20 bytes do not fit, and the latch keeps the short line after them out too.
    assert_eq!(got().len(), RELAY_MAX - 9);
    assert_eq!(r.omitted, 21 + 2);
    assert_eq!(READER.with_borrow(|r| r.1), 1, "no write once full");

    // A line that makes `shown` exactly `RELAY_MAX` is shown; the next one is not.
    let mut r = relay(&[]);
    r.take(0, &[&vec![b'x'; RELAY_MAX - 1][..], b"\nz\n"].concat());
    assert_eq!(got().len(), RELAY_MAX);
    assert_eq!(r.omitted, 2);

    let mut r = relay(&[]);
    r.take(1, &vec![b'w'; RELAY_MAX + 1]);
    // Cut at once, not held, and counted without a newline it never had; the newline after it
    // ends an empty line, which counts 1.
    assert_eq!(r.omitted, RELAY_MAX + 1);
    r.take(1, b"\n");
    assert_eq!(got(), "");
    assert_eq!(r.omitted, RELAY_MAX + 2);
}
