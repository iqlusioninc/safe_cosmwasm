"""Algorithm.antt in Python, against CosmWasm's test vectors and Wycheproof's for secp256k1."""
import json, hashlib, glob, os, random, sys
P=2**256-2**32-977; N=0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141; A=0; B=7
G=(0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798,0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8,1)
t=lambda a,b:a*b%P; sub=lambda a,b:(a+P-b)%P
def dbl(p):
    x,y,z=p; yy=t(y,y); s=t(4,t(x,yy)); zz=t(z,z); m=(t(3,t(x,x))+t(A,t(zz,zz)))%P; X=sub(t(m,m),t(2,s))
    return X,sub(t(m,sub(s,X)),t(8,t(yy,yy))),t(2,t(y,z))
def add(p,q):
    if p[2]==0: return q
    if q[2]==0: return p
    pp=t(p[2],p[2]); qq=t(q[2],q[2]); u=t(p[0],qq); s=t(p[1],t(qq,q[2])); h=sub(t(q[0],pp),u); r=sub(t(q[1],t(pp,p[2])),s)
    if h==0: return dbl(p) if r==0 else (1,1,0)
    hh=t(h,h); hhh=t(h,hh); v=t(u,hh); X=sub(sub(t(r,r),hhh),t(2,v)); return X,sub(t(r,sub(v,X)),t(s,hhh)),t(h,t(p[2],q[2]))
def table(p):
    o=[(1,1,0)]
    for _ in range(15): o.append(add(o[-1],p))
    return o
def combine(p,q,u,v):
    a,b=table(p),table(q); o=(1,1,0)
    for i in range(63,-1,-1):
        for _ in range(4): o=dbl(o)
        o=add(add(o,a[u>>4*i&15]),b[v>>4*i&15])
    return o
def verify(h,sig,key):
    if len(h)!=32: return 3
    if len(sig)!=64: return 4
    if not key or not (key[0] in(2,3) and len(key)==33 or key[0]==4 and len(key)==65): return 5
    r=int.from_bytes(sig[:32],'big'); s=int.from_bytes(sig[32:],'big')
    if not(0<r<N and 0<s<N): return 10
    x=int.from_bytes(key[1:33],'big')
    if x>=P: return 10
    c=(x*(x*x+A)+B)%P
    if key[0]==4: y=int.from_bytes(key[33:],'big')
    else:
        y=pow(c,(P+1)//4,P)
        if y%2!=key[0]%2: y=sub(0,y)
    if y>=P or y*y%P!=c: return 10
    w=pow(s,N-2,N); z=int.from_bytes(h,'big')%N; o=combine(G,(x,y,1),z*w%N,r*w%N)
    if o[2]==0: return 1
    zz=t(o[2],o[2]); return 0 if r*zz%P==o[0] or r+N<P and (r+N)*zz%P==o[0] else 1
def recover(h,sig,odd):
    """The code, or the key in hexadecimal."""
    if len(h)!=32: return '3'
    if len(sig)!=64: return '4'
    if odd>1: return '6'
    r=int.from_bytes(sig[:32],'big'); s=int.from_bytes(sig[32:],'big')
    if not(0<r<N and 0<s<N): return '10'
    c=(r*(r*r+A)+B)%P; y=pow(c,(P+1)//4,P)
    if y%2!=odd: y=sub(0,y)
    if y*y%P!=c: return '10'
    w=pow(r,N-2,N); z=int.from_bytes(h,'big')%N; q=combine(G,(r,y,1),-z%N*w%N,s*w%N)
    if q[2]==0: return '10'
    i=pow(q[2],P-2,P); return '04%064x%064x'%(q[0]*i*i%P,q[1]*i*i*i%P)
def der(b):
    """A signature in DER as r and s in 64 bytes, or None: as the tests of cosmwasm-crypto read it."""
    try:
        def num(b):
            if b[0]!=2 or b[1]>=128 or b[1]==0 or len(b)<2+b[1]: raise ValueError
            x=b[2:2+b[1]]
            if x[0]>=128 or len(x)>1 and x[0]==0 and x[1]<128: raise ValueError
            return int.from_bytes(x,'big'),b[2+b[1]:]
        if b[0]!=0x30 or b[1]!=len(b)-2: return None
        r,b=num(b[2:]); s,b=num(b)
        return None if b or r>>256 or s>>256 else r.to_bytes(32,'big')+s.to_bytes(32,'big')
    except (ValueError,IndexError): return None
def vectors(d):
    """hash, signature, key, whether it is valid"""
    for v in json.load(open(d+'/secp256k1_tests.json')):
        for k in ('public_key','public_key_uncompressed','public_key_compressed','pubkey'):
            if k in v: yield bytes.fromhex(v['message_hash']),bytes.fromhex(v['signature']),bytes.fromhex(v[k]),True
    for name,h in (('sha256',hashlib.sha256),('sha3_256',hashlib.sha3_256)):
        for g in json.load(open(f'{d}/wycheproof/ecdsa_secp256k1_{name}_test.json'))['testGroups']:
            key=bytes.fromhex((g.get('publicKey') or g.get('key'))['uncompressed'])
            for v in g['tests']:
                sig=der(bytes.fromhex(v['sig']))
                if sig: 
                    for k in (key,bytes([2+key[64]%2])+key[1:33]): yield h(bytes.fromhex(v['msg'])).digest(),sig,k,v['result']!='invalid'
                elif v['result']=='valid': print('a valid signature that der() refuses',v['tcId'],v['comment'])
def case(v): h,s,k,ok=v; return ok,verify(h,s,k)
if __name__=='__main__':
    import collections, multiprocessing as mp
    with mp.Pool(4) as pool: c=collections.Counter(pool.map(case,list(vectors(sys.argv[1])),8))
    print(c); assert all(ok==(code==0) for ok,code in c)
