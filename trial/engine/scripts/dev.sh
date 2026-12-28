#!/bin/bash
# dev.sh, in the jail: the engine without its proofs, to try it out
set -euo pipefail
. "$(dirname "$0")/crates.sh"; mapfile -t o < /w/out/objects
"$RATTLE" link --unproved --crate-name engine --output /w/out/dev --image /w/out/image "${o[@]}"
