"""crypto_verify.py COSMWASM: queries for CosmWasm's own contract crypto-verify, one in each line, for `harness queries`. They use the values of its tests in
contracts/crypto-verify/tests/integration.rs, as they are and damaged."""
import base64, hashlib, json, re, sys
text = open(sys.argv[1] + '/contracts/crypto-verify/tests/integration.rs').read(); b = lambda x: base64.b64encode(bytes(x)).decode()
const = dict(re.findall(r'const (\w+): &str\s*=\s*r?#?"((?:[^"]|"(?!#?;))*)"#?;', text)); raw = {k: bytes.fromhex(v) for k, v in re.findall(r'const (\w+): &\[u8\]\s*=\s*&hex!\("(\w+)"\)', text)}
said = lambda kind, **m: print(json.dumps({kind: m}, separators=(',', ':')))
def flipped(x, i=5): x = bytearray(x); x[i % len(x)] ^= 1; return x
for kind, name in (('verify_cosmos_signature', 'SECP256K1'), ('verify_secp256_r1_signature', 'SECP256R1'), ('verify_tendermint_signature', 'ED25519')):
    m, s, k = [bytes.fromhex(const[f'{name}_{x}_HEX']) for x in ('MESSAGE', 'SIGNATURE', 'PUBLIC_KEY')]
    keys = [k, b'', k[:-1], flipped(k)] + ([bytes([2 + k[64] % 2]) + k[1:33], bytes([3 - k[64] % 2]) + k[1:33]] if len(k) == 65 else [])
    for mm in (m, flipped(m), b''):
        for ss in (s, flipped(s), flipped(s, 40), s[:-1], s + b'x', bytes(64), b'\xff' * 64):
            for kk in keys: said(kind, message=b(mm), signature=b(ss), public_key=b(kk))
m, s, who = const['ETHEREUM_MESSAGE'], bytes.fromhex(const['ETHEREUM_SIGNATURE_HEX']), const['ETHEREUM_SIGNER_ADDRESS']
for mm in (m, m + '!'):
    for ss in (s, flipped(s), flipped(s, 40), s[:64] + b'\x1c', s[:64] + b'\x1d', s[:64] + b'\0', b'\x1c' * 65, s[:-1]):
        for ww in (who, who.lower(), who[:-1] + 'd'): said('verify_ethereum_text', message=mm, signature=b(ss), signer_address=ww)
body = text[text.index('fn verify_ethereum_transaction_works'):]; hexed = {k: bytes.fromhex(v) for k, v in re.findall(r'let (data|r|s) = hex!\("(\w+)"\)', body)}
for r in (hexed['r'], flipped(hexed['r'])):
    for v in (0x2b, 0x2c, 27): said('verify_ethereum_transaction', **{'from': re.search(r'let from = "(\w+)"', body)[1]}, to=re.search(r'let to = "(\w+)"', body)[1], nonce=0xe1, gas_limit=str(0x226c8), gas_price=str(0x3b9aca00),
        value=str(0x53177c), data=b(hexed['data']), chain_id=4, r=b(r), s=b(hexed['s']), v=v)
lists = [[bytes.fromhex(const[f'ED25519_{x}{n}_HEX']) for n in ('', '2')] for x in ('MESSAGE', 'SIGNATURE', 'PUBLIC_KEY')]; (m, m2), (s, s2), (k, k2) = lists
for ms in ([m, m2], [m], [m2], [m2, m], [m, flipped(m2)], [m, m2, m], []):
    for ss in ([s, s2], [s], [s, s], [s2, s2], [s, flipped(s2)], [s, s2[:-1]], [s, s2, s], []):
        for ks in ([k, k2], [k], [k2], [k, k], [k, k2[:-1]], [k, k2, k], []): said('verify_tendermint_batch', messages=[*map(b, ms)], signatures=[*map(b, ss)], public_keys=[*map(b, ks)])
long = b'long' * 300
for n in range(5): said('verify_tendermint_batch', messages=[b(long)], signatures=[b(s)] * n, public_keys=[b(k)] * n)
w = {k[9:]: v for k, v in raw.items() if k.startswith('WEBAUTHN_')}
for json_ in (const['WEBAUTHN_CLIENT_DATA_JSON'], const['WEBAUTHN_CLIENT_DATA_JSON'] + 'tampering'):
    for r in (w['SIGNATURE_R'], flipped(w['SIGNATURE_R'], 0)):
        for x in (w['PUBLIC_KEY_X'], flipped(w['PUBLIC_KEY_X'])): said('verify_webauthn', authenticator_data=b(w['AUTHENTICATOR_DATA']), client_data_json=json_, challenge=b(w['CHALLENGE']), x=b(x), y=b(w['PUBLIC_KEY_Y']), r=b(r), s=b(w['SIGNATURE_S']))
pk_leo = bytes.fromhex(re.search(r'const PK_LEO_MAINNET: \[u8; 48\] = hex!\("(\w+)"\)', text)[1]); pk_quick = bytes.fromhex(re.search(r'const PK_QUICKNET: \[u8; 96\] = hex!\("(\w+)"\)', text)[1])
dst = dict(re.findall(r'const (DOMAIN_HASH_TO_G[12]): &\[u8\] = b"([^"]+)";', text)); g1 = text[text.index('fn bls12_381_verifies_g1'):]; g2 = text[text.index('fn bls12_381_verifies_g2'):]
drand = lambda round_, previous: hashlib.sha256(previous + round_.to_bytes(8, 'big')).digest()
hexes = lambda body: re.findall(r'hex::decode\("(\w+)"\)', body)
for kind, pk, (sig,), m, d in (('verify_bls12_pairing_equality_g1', pk_leo, hexes(g1)[1:2], drand(72785, bytes.fromhex(hexes(g1)[0])), dst['DOMAIN_HASH_TO_G2'].encode()),
                               ('verify_bls12_pairing_equality_g2', pk_quick, hexes(g2)[:1], drand(123, b''), dst['DOMAIN_HASH_TO_G1'].encode())):
    sig = bytes.fromhex(sig)
    for mm in (m, flipped(m), b''):
        for ss in (sig, flipped(sig), flipped(sig, 0), sig[:-1], b''):
            for pp in (pk, flipped(pk, 30), pk[:-1]):
                for dd in (d, d[:-1], b''): said(kind, signature=b(ss), pubkey=b(pp), msg=b(mm), dst=b(dd))
print('{"list_verification_schemes":{}}')
