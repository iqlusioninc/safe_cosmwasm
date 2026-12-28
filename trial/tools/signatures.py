"""signatures.py PROGRAM TESTDATA [REFERENCE] [SIGNATURES] [SEED]: the program against signature_model.py and what CosmWasm's and Wycheproof's vectors say, with random
signatures of each curve and damaged ones besides. REFERENCE is the program in signatures/reference, which asks cosmwasm-crypto. TESTDATA is packages/crypto/testdata of CosmWasm."""
import collections, multiprocessing as mp, os, random, subprocess, sys, time
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__))); import signature_model as M
count,seed=[int(x) for x in sys.argv[4:]]+[300,4][len(sys.argv[4:]):]; rnd=random.Random(seed)
def affine(p): i=pow(p[2],-1,M.P); return p[0]*i*i%M.P,p[1]*i*i*i%M.P
def mul(k,p=None):
    o=(1,1,0)
    for b in bin(k)[2:]:
        o=M.dbl(o)
        if b=='1': o=M.add(o,p or M.G)
    return o
b32=lambda x:x.to_bytes(32,'big')
def told(x,y): return rnd.choice([b'\4'+b32(x)+b32(y),bytes([2+y%2])+b32(x)])
def signed(z=None):
    d,k=rnd.randrange(1,M.N),rnd.randrange(1,M.N); h=b32(rnd.getrandbits(256) if z is None else z); x,y=affine(mul(d)); r=affine(mul(k))[0]%M.N
    s=pow(k,-1,M.N)*(int.from_bytes(h,'big')+r*d)%M.N; return h,b32(r)+b32(s),told(x,y)
def tries(curve):
    M.use(curve); cases=list(M.vectors(sys.argv[2],curve))
    for i in range(count):
        h,s,k=signed(rnd.choice([None,None,0,M.N,2**256-1])); cases.append((h,s,k,True))
        what=[h,s,k]; j=rnd.randrange(3); t=bytearray(what[j]); q=rnd.randrange(len(t)); t[q]^=1<<rnd.randrange(8); what[j]=bytes(t); cases.append((*what,None))
        if i%10==0:
            for j in range(3): what=[h,s,k]; what[j]=what[j][:rnd.randrange(len(what[j]))]; cases.append((*what,None if len(what[2])==1 else False))
            for r in (0,M.N,M.N-1,2**256-1): cases.append((h,b32(r)+s[32:],k,None)); cases.append((h,s[:32]+b32(r),k,None))
            cases.append((h,s,b'\4'+b32(M.P)+k[1:33],None)); cases.append((h,s,b'\2'+b32(rnd.randrange(M.P)),None))
    # The point of the signature has an x that isn't below the order.
    far=0
    while far<20:
        x=M.N+rnd.randrange(1,min(M.P-M.N,2**rnd.randrange(8,120))); c=(x*(x*x+M.A)+M.B)%M.P; y=pow(c,(M.P+1)//4,M.P)
        if y*y%M.P!=c: continue
        far+=1; h,s=rnd.getrandbits(256),rnd.randrange(1,M.N); w=pow(x,-1,M.N); key=affine(M.combine(M.G,(x,y,1),-h*w%M.N,s*w%M.N)); cases.append((b32(h),b32(x-M.N)+b32(s),told(*key),True))
    # A key of one byte is the parameter of a recovery: every signature with some, and a few with one that is too large.
    for h,s,k,_ in list(cases):
        for parameter in (0,1,2+rnd.randrange(2))+((rnd.randrange(4,256),) if rnd.randrange(20)==0 else ()): cases.append((h,s,bytes([parameter]),None))
    # The key would be zero: s R = hash G.
    for i in range(5):
        k=rnd.randrange(1,M.N); x,y=affine(mul(k)); r=x%M.N; s=rnd.randrange(1,M.N); cases.append((b32(s*k%M.N),b32(r)+b32(s),bytes([y%2]),None)); cases.append((b32(s*k%M.N),b32(r)+b32(M.N-s),bytes([1-y%2]),None))
    return [(curve,*c) for c in cases]
cases=tries(0)+tries(1)
data=b''.join(bytes([c,len(h),len(s),len(k)])+h+s+k for c,h,s,k,_ in cases)
if sys.argv[1]=='save': open(sys.argv[3],'wb').write(data); sys.exit()  # for `harness signatures`: save TESTDATA FILE SIGNATURES SEED
def asked(program): t=time.time(); out=subprocess.run([program],input=data,capture_output=True).stdout.decode().split(); return out,time.time()-t
def model(c): M.use(c[0]); return M.recover(*c[1:3],c[3][0]) if len(c[3])==1 else str(M.verify(*c[1:4]))
got,t=asked(sys.argv[1]); assert len(got)==len(cases),(len(got),len(cases))
with mp.Pool(4) as pool: want=pool.map(model,cases,16)
bad=0
for curve in (0,1):
    mine=[(a,b,c) for a,b,c in zip(got,want,cases) if c[0]==curve]; wrong=[x for x in mine if x[0]!=x[1] or x[2][4] is not None and x[2][4]!=(x[0]=='0')]; bad+=len(wrong)
    print('secp256'+'kr'[curve]+'1:',len(mine),'cases',dict(collections.Counter('a key' if len(a)>2 else a for a,_,_ in mine)),'wrong:',len(wrong),wrong[:2])
n=sum(x in('0','1') or len(x)>2 for x in got); print(f'{t/n*1e6:.0f} us for each that computes')
if sys.argv[3:]:
    other,s=asked(sys.argv[3]); differ=sum(a!=b for a,b in zip(got,other))+abs(len(got)-len(other)); bad+=differ
    print('against cosmwasm-crypto:',differ,'differ;',f'it takes {s/n*1e6:.0f} us')
sys.exit(bad>0)
