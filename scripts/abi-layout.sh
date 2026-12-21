#!/usr/bin/env bash
# Compiles the C ABI header the way a C and a C++ customer does, and writes the layout the C
# compiler sees to target/abi-layout.txt (compared with the Rust structs by tests/layout.rs).
set -euo pipefail
cd "$(dirname "$0")/.."

include=crates/wisesip-abi/include
layout_c=crates/wisesip-abi/tests/layout.c
mkdir -p target
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cc -std=c11 -Wall -Werror -I "$include" -o "$work/layout" "$layout_c"
"$work/layout" > "$work/layout.txt"
mv "$work/layout.txt" target/abi-layout.txt

cc -std=c11 -Wall -Werror -fsyntax-only -x c "$include/wisesip.h"
c++ -std=c++17 -Wall -Werror -fsyntax-only -x c++ "$include/wisesip.h"
echo "abi layout: $(wc -l < target/abi-layout.txt | tr -d ' ') lines in target/abi-layout.txt"
