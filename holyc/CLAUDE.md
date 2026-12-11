# holyc testing rules

These extend "Testing" in the root `CLAUDE.md`.

- The 500 `.HC` and 7 `.HH` files from the ISO are the parser's corpus. Account for every file as parsed or rejected by a declaration rule verified on 5.03, with disjoint counts and the rejection diagnostic reported. Rejected files are not parsed successes; do not exempt files by name.
- A back-end change is not done until the differential set (`cargo test -p holyc --test diff`) passes. A new program gets its `.txt` from `diff_ref.py`; it prints no `$`, no addresses or times, and compiles on the original without warnings.
