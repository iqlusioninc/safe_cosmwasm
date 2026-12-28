#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# qemu.sh TOOLCHAIN WORK [SEEDS [CASES]]: compares the model with qemu, on CASES random instructions for each of SEEDS seeds, a quarter as
# many words that it must refuse, and 30 runs of echo.s, which receives from a socket. Needs aarch64-linux-gnu-as and -ld, and qemu-aarch64.
set -euo pipefail
here=$(dirname "$(realpath "$0")") tc=$(realpath "$1") seeds=${3:-4} cases=${4:-2400}; mkdir -p "$2"; w=$(realpath "$2")
mkdir -p "$w"/{tests,libs/ArmThread,libs/X86,libs/X86User}; cp "$here"/{Testing,Whole}.antt "$w/tests/"
python3 - "$tc" "$w" "$(realpath "$here/../ArmThread")" <<'PY'
import json, sys
tc, w, model = sys.argv[1:]; r = tc + '/src/rattle'
m = {'std': r + '/antt/lib', 'native': r + '/antt/lib/native'}
def put(name, src, mounts): json.dump({'name': name, 'src': src, 'mounts': mounts, 'native-extensions': ['nat']}, open(f'{w}/{"tests" if name == "ArmTests" else "libs/" + name}/antt-project.json', 'w'))
put('X86', tc + '/more/X86', m)
m = {**m, 'X86': w + '/libs/X86', 'RattleIeee': r + '/logic/semantics/ieee', 'RattleIntegers': r + '/logic/semantics/integers'}
put('X86User', tc + '/more/X86User', {k: m[k] for k in ('std', 'native', 'X86')})
m['X86User'] = w + '/libs/X86User'; put('ArmThread', model, m); m['ArmThread'] = w + '/libs/ArmThread'; put('ArmTests', '.', m)
PY
one() {
  mkdir -p "$w/run$1"; python3 "$here/gen.py" "$1" "$cases" "$w/run$1"
  cp "$w/run$1/Cases.antt" "$w/tests/Run$1.antt"; bash "$here/mkrefused.sh" "$w/run$1/rejected.txt" > "$w/tests/Refused$1.antt"
}
p=(); for s in $(seq "$seeds"); do one "$s" & p+=($!); done; for x in "${p[@]}"; do wait "$x"; done
aarch64-linux-gnu-as -o "$w/echo.o" "$here/echo.s"; aarch64-linux-gnu-ld -static --build-id=none -z noseparate-code -o "$w/echo" "$w/echo.o"
python3 "$here/recv.py" "$(command -v qemu-aarch64)" "$w/echo" "$w/tests/Echo.antt" 1 30
{ echo "pub mod Testing"; echo "pub mod Whole"; echo "pub mod Echo"; for s in $(seq "$seeds"); do echo "pub mod Run$s"; echo "pub mod Refused$s"; done; } > "$w/tests/Lib.antt"
cd "$w/tests"; ANTT_CACHE_DIR=$w/cache "$tc/bin/antt" check -j "${THREADS:-8}" . > "$w/log" 2>&1 || { grep -v 'warning\|note:' "$w/log" | grep '^\./' | cut -c1-300 | head; exit 1; }
grep "library \`ArmTests\`" "$w/log" | cut -c1-200
