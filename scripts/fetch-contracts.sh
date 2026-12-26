#!/bin/sh
# Fetches the contracts used by the tests, at pinned versions.
set -eu
cd "$(dirname "$0")/.."
REV=b7da6a4d373f5fdb7cd752f855271ed9909ec1ce
D=target/contracts
mkdir -p $D
if [ ! -d target/cosmwasm-src/.git ]; then git init -q target/cosmwasm-src; fi
(cd target/cosmwasm-src && git fetch -q --depth 1 https://github.com/CosmWasm/cosmwasm.git $REV && git checkout -q $REV)
find target/cosmwasm-src/packages/vm/testdata -type f -name '*.wasm' ! -name corrupted.wasm -exec cp {} $D/ \;
P=https://github.com/CosmWasm/cw-plus/releases/download/v1.1.0
for c in cw1_subkeys cw1_whitelist cw20_base cw20_ics20 cw3_fixed_multisig cw3_flex_multisig cw4_group cw4_stake; do
  [ -f $D/$c.wasm ] || curl -sfL -o $D/$c.wasm $P/$c.wasm
done
[ -f $D/cw721_base.wasm ] || curl -sfL -o $D/cw721_base.wasm \
  https://github.com/CosmWasm/cw-nfts/releases/download/v0.18.0/cw721_base.wasm
ls $D | wc -l
