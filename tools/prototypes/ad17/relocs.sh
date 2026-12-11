#!/bin/sh
# T2 (docs/AD17-Linker.md): what an in-house linker would have to handle. For each staticlib
# given, prints its member count, the relocation types its objects use, the section kinds,
# the symbol bindings and the dynamic relocations of the image Wild made from it.
# Usage: relocs.sh ARCHIVE.a [IMAGE.ELF]   (inside templeos-build; needs binutils)
set -eu
a=$1
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
(cd "$d" && ar x "$a")
echo "== $a: $(ar t "$a" | wc -l) members, $(ls "$d" | wc -l) distinct names"
echo "-- relocation types (count)"
readelf -rW "$d"/*.o 2>/dev/null | awk '$3 ~ /^R_X86_64_/ {print $3}' | sort | uniq -c | sort -rn
echo "-- section types and name prefixes (count)"
readelf -SW "$d"/*.o 2>/dev/null | awk '/^ *\[ *[0-9]+\]/ {sub(/^ *\[ *[0-9]+\] */, ""); n=$1; sub(/\..*/, "", n);
  split($1, p, "."); print $2, "." p[2]}' | sort | uniq -c | sort -rn | head -40
echo "-- section groups (COMDAT): $(readelf -gW "$d"/*.o 2>/dev/null | grep -c '^COMDAT group')"
echo "-- symbol binding and type (count)"
readelf -sW "$d"/*.o 2>/dev/null | awk '$1 ~ /^[0-9]+:$/ {print $5, $4, ($7 == "UND" ? "UND" : "def")}' |
  sort | uniq -c | sort -rn
if [ $# -gt 1 ]; then
  echo "== $2"
  readelf -lW "$2" | sed -n '/Program Headers/,/Section to Segment/p'
  echo "-- dynamic relocations (count)"
  readelf -rW "$2" | awk '$3 ~ /^R_X86_64_/ {print $3}' | sort | uniq -c
  readelf -SW "$2" | sed -n '/Section Headers/,/Key to/p'
fi
