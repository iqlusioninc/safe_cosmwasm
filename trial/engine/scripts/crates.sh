# The crates that the engine stands on, and the options that name them. CRATES has all below it but the standard library's.
. /tc/scripts/common.sh
CRATES=(std_lemmas goal_lemmas machine x64 x64_support parts x64_encode x64_theory x64_performs sig wasm)
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
for c in "${CRATES[@]}"; do i+=(--interface /w/clib/$c.rti --codegen-interface /w/clib/$c.rtc); done
j=("${i[@]}"); for c in host wasmc; do j+=(--interface /w/elib/$c.rti --codegen-interface /w/elib/$c.rtc); done
