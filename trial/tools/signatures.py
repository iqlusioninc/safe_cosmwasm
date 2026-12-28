"""signatures.py PROGRAM TESTDATA [REFERENCE] [SIGNATURES] [SEED]: the program against signature_model.py and what CosmWasm's and Wycheproof's vectors say, with random
signatures and damaged ones besides. REFERENCE is the program in signatures/reference, which asks cosmwasm-crypto. TESTDATA is packages/crypto/testdata of CosmWasm."""
import sys, os, random, subprocess, time
here=os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, here); import signature_model as M, multiprocessing as mp
count,seed=[int(x) for x in sys.argv[4:]]+[400,4][len(sys.argv[4:]):]; rnd=random.Random(seed); cases=[(h,s,k,ok) for h,s,k,ok in M.vectors(sys.argv[2])]
def affine(p): i=pow(p[2],-1,M.P); return p[0]*i*i%M.P,p[1]*i*i*i%M.P
def mul(k,p=M.G):
    o=(1,1,0)
    for b in bin(k)[2:]:
        o=M.dbl(o)
        if b=='1': o=M.add(o,p)
    return o
b32=lambda x:x.to_bytes(32,'big')
def signed(z=None):
    d,k=rnd.randrange(1,M.N),rnd.randrange(1,M.N); h=b32(rnd.getrandbits(256) if z is None else z); x,y=affine(mul(d)); r=affine(mul(k))[0]%M.N
    s=pow(k,-1,M.N)*(int.from_bytes(h,'big')+r*d)%M.N; key=rnd.choice([b'\4'+b32(x)+b32(y),bytes([2+y%2])+b32(x)]); return h,b32(r)+b32(s),key
for i in range(count):
    h,s,k=signed(rnd.choice([None,None,0,M.N,2**256-1])); cases.append((h,s,k,True))
    what=[h,s,k]; j=rnd.randrange(3); t=bytearray(what[j]); q=rnd.randrange(len(t)); t[q]^=1<<rnd.randrange(8); what[j]=bytes(t); cases.append((*what,None))
    if i%10==0:
        for j in range(3): what=[h,s,k]; what[j]=what[j][:rnd.randrange(len(what[j]))]; cases.append((*what,False))
        for r in (0,M.N,M.N-1,2**256-1): cases.append((h,b32(r)+s[32:],k,None)); cases.append((h,s[:32]+b32(r),k,None))
        cases.append((h,s,b'\4'+b32(M.P)+k[1:33],None)); cases.append((h,s,b'\2'+b32(rnd.randrange(M.P)),None))
# A key of one byte is the parameter of a recovery: every signature with both, and some with another.
for h,s,k,_ in list(cases):
    for odd in (0,1)+((rnd.randrange(2,256),) if rnd.randrange(20)==0 else ()): cases.append((h,s,bytes([odd]),None))
# The key that is no point: s R = hash G.
for i in range(5):
    k=rnd.randrange(1,M.N); x,y=affine(mul(k)); s=rnd.randrange(1,M.N); cases.append((b32(s*k%M.N),b32(x)+b32(s),bytes([y%2]),None)); cases.append((b32(s*k%M.N),b32(x)+b32(M.N-s),bytes([1-y%2]),None))
data=b''.join(bytes([len(h),len(s),len(k)])+h+s+k for h,s,k,_ in cases)
def asked(program): t=time.time(); out=subprocess.run([program],input=data,capture_output=True,text=False).stdout.decode().split(); return out,time.time()-t
got,t=asked(sys.argv[1])
def model(c): return M.recover(*c[:2],c[2][0]) if len(c[2])==1 else str(M.verify(*c[:3]))
with mp.Pool(4) as pool: want=pool.map(model,cases,16)
import collections; assert len(got)==len(cases),(len(got),len(cases))
bad=sum(a!=b or ok is not None and ok!=(a=='0') and len(c[2])!=1 for a,b,c in zip(got,want,cases) for ok in [c[3]])
n=sum(x in('0','1') or len(x)>2 for x in got); print(len(cases),'cases',dict(collections.Counter('a key' if len(x)>2 else x for x in got)),'wrong:',bad,f'{t/n*1e6:.0f} us for each that computes'); 
if sys.argv[3:]:
    other,s=asked(sys.argv[3]); differ=sum(a!=b for a,b in zip(got,other))+abs(len(got)-len(other)); bad+=differ
    print('against cosmwasm-crypto:',differ,'differ;',f'it takes {s/n*1e6:.0f} us')
sys.exit(bad>0)
