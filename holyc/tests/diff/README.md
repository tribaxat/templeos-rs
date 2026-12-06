# Differential test programs

Each `Name.HC` is a HolyC program and `Name.txt` is what the original TempleOS 5.03 printed when it ran the program on the reference machine. `holyc/tests/diff.rs` compiles each program with the new back end, runs it with the mock kernel and compares the bytes.

- `py -I tools/scripts/diff_ref.py` fetches `Name.txt` for every program whose output is missing or older than the program; `--all` fetches all of them again.
- `DIFF=Name cargo test -p holyc --test diff` runs one program. What this build printed is written to `target/tmp/diff/Name.out`.
- A copy of a demo names the original file and each edit in its first comment. Copies without such a comment are unchanged.

## Float differences

None. Every program, including `PrintFloat`, `Float` and `FloatQuirks`, matches byte for byte. The powers of ten that `Print` and the lexer use repeat the original's x87 `_POW10`, which is what makes the last digits agree.

## Findings from the reference machine

- `throw(1)` hangs 5.03: the exception log cannot print byte 1. Test programs throw letter codes.
- An initialised `[]` array fails on 5.03 with "Missing ';'", global or static, so `Demo/GlblVars.HC` fails as shipped.
- Array parameters are an error ("No arrays in fun args").
