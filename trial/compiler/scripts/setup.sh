#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# setup.sh TOOLCHAIN RATTLE OUT: makes OUT, a copy of TOOLCHAIN (as ../runtime/README.md describes) with what the
# proofs of machine code need besides: the compiler's lemmas, its model of x86-64 and its encoder, from RATTLE,
# the `rattle/` folder of a source tree in which Rattle was built.
set -euo pipefail
t=$(realpath "$1") r=$(realpath "$2") out=$(realpath -m "$3") here=$(dirname "$(realpath "$0")")
[ ! -e "$out" ] || { echo "$out is there already" >&2; exit 1; }
mkdir -p "$out"/{more,crates}; cp -a "$t"/{bin,rlib,src,scripts,logic} "$out"/
b=compiler/backend
cp "$out/logic/linux.hashes" "$out/logic/x86.hashes"; cp "$out/logic/linux_roots.txt" "$out/logic/x86_roots.txt"
while read -r n f; do
  mkdir -p "$out/more/$n"; cp -rL "$r/$f/." "$out/more/$n/"
  mapfile -t l < <(find "$out/more/$n" -name '*.antt' -printf '%P\n' | sort)
  bash "$r/bazel/hash_library.sh" "$n" "$out/more/$n" "${l[@]}" >> "$out/logic/x86.hashes"
  echo "$n /tc/more/$n" >> "$out/logic/x86_roots.txt"
done <<L
RattleBehavior $b/refinement/behavior/src
RattleInstances $b/refinement/instances/src
RattleFunction $b/refinement/function/src
RattleThreads $b/refinement/threads/src
RattleUsable $b/abi/layout/usable/src
RattleTables $b/abi/tables/model/src
RattleTableRuntime $b/abi/tables/runtime/src
RattleTableAssembly $b/abi/tables/assembly/src
RattleTableCache $b/abi/tables/cache/src
RattleLists compiler/base/lists/src
RattleLemmas compiler/lemmas/src
X86 build/x86-model/x86
X86User build/x86-model/x86-user
RattleX86Words $b/refinement/model/words/src
RattleX86Arithmetic $b/refinement/model/arithmetic/src
RattleX86Floats $b/refinement/model/floats/src
RattleX86Decoding $b/refinement/model/decoding/src
RattleX86Execution $b/refinement/model/execution/src
RattleX86Instructions $b/refinement/model/instructions/src
RattleX86Process $b/refinement/model/process/src
RattleX86Thread examples/exprc/logic/src
L
cp "$r/bazel/hash_library.sh" "$out/scripts/"
while read -r n f; do
  mkdir -p "$out/crates/$n"
  for s in src specs lemmas proofs; do [ ! -d "$r/compiler/$f/$s" ] || cp -rL "$r/compiler/$f/$s" "$out/crates/$n/"; done
done <<L
std_lemmas lemmas/std
goal_lemmas lemmas/goals
machine backend/x86/machine
x64 backend/x86/inst
x64_support backend/x86/support
parts backend/x86/encode/parts
x64_encode backend/x86/encode
x64_theory backend/x86/theory/laws
x64_performs backend/x86/theory/performs
L
cp "$here/crates.sh" "$out/scripts/"
echo "made $out"
