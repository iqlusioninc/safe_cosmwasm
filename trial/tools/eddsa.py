"""eddsa.py PROGRAM TESTDATA [REFERENCE] [SIGNATURES] [SEED]: the program on Ed25519 signatures and batches against eddsa_model.py and what CosmWasm's vectors say. REFERENCE is
the program in signatures/reference, which asks cosmwasm-crypto. TESTDATA is packages/crypto/testdata of CosmWasm."""
import collections, hashlib, json, multiprocessing as mp, os, random, subprocess, sys, time
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__))); import eddsa_model as M
count,seed=[int(x) for x in sys.argv[4:]]+[300,4][len(sys.argv[4:]):]; rnd=random.Random(seed); b32=lambda x:x.to_bytes(32,'little')
def affine(p): i=pow(p[2],-1,M.P); return p[0]*i%M.P,p[1]*i%M.P
def told(p): x,y=affine(p); return b32(y|(x%2)<<255)
# The points of small order, also in the forms that have y at or above the field's order, or the sign of an x that is 0.
torsion=next(q for y in range(2,99) if (p:=M.decode(y)) and (r:=M.mul(q:=M.mul(p,M.L),4))[1]!=r[2])
small=[M.mul(torsion,i) for i in range(8)]
odd=sorted({b32(y+k*M.P|sign<<255) for p in small for y in [affine(p)[1]] for k in (0,1) for sign in (0,1) if y+k*M.P<2**255})
def hashed(r,key,message): return M.le(hashlib.sha512(r+key+message).digest())%M.L
def signed(size=None,twist=None):
    """A valid signature. With `twist`, points of small order are added to the key and to R."""
    message=rnd.randbytes(rnd.choice([0,1,32,47,48,111,112,rnd.randrange(300)]) if size is None else size); a,r=rnd.randrange(1,M.L),rnd.randrange(1,M.L); A,R=M.mul(M.B,a),M.mul(M.B,r)
    if twist: A=M.add(A,rnd.choice(small)); R=M.add(R,rnd.choice(small))
    key,R=told(A),told(R); return message,R+b32((r+hashed(R,key,message)*a)%M.L),key
def damaged(case):
    what=list(case); j=rnd.randrange(3)
    if not what[j]: j=1
    t=bytearray(what[j]); t[rnd.randrange(len(t))]^=1<<rnd.randrange(8); what[j]=bytes(t); return tuple(what)
def cut(case,j): what=list(case); what[j]=rnd.choice([what[j][:rnd.randrange(max(1,len(what[j])))],what[j]+b'\0']); return tuple(what)
ones=[]
for v in json.load(open(sys.argv[2]+'/ed25519_tests.json')): ones.append((bytes.fromhex(v['message']),bytes.fromhex(v['signature']),bytes.fromhex(v['pubkey']),0))
for i in range(count):
    case=signed(twist=i%4==0); ones.append((*case,0)); ones.append((*damaged(case),None))
    m,s,k=case
    if i%10==0:
        ones.append((*cut(case,1),4)); ones.append((*cut(case,2),5)); ones.append((*cut(cut(case,2),1),4))
        big=M.le(s[32:])+M.L*rnd.choice([1,1,2,8]); ones.append((m,s[:32]+b32(big),k,1))
        for x in (0,M.L-1,M.L,2**256-1): ones.append((m,s[:32]+b32(x),k,None))
        ones.append((m,rnd.randbytes(32)+s[32:],k,None)); ones.append((m,s,rnd.randbytes(32),None))
for a in odd:
    for r in odd: ones.append((b'Zcash',r+bytes(32),a,0)); ones.append((b'x',r+b32(1),a,1))
for size in (4096,65535): ones.append((*signed(size),0)); ones.append((*damaged(signed(size)),1))
batches=[([],[],[],0),([b'm'],[],[],0),([],[],[signed()[2]],0),([b'm'],[],[b'k'],7),([b'a',b'b'],[],[],7)]
for i in range(count//4):
    n=rnd.randrange(1,6); all_=[signed(twist=rnd.randrange(3)==0) for _ in range(n)]; kind=rnd.randrange(5)
    if kind==0:  # one message
        m=all_[0][0]; new=[]
        for _ in range(n): a,r=rnd.randrange(1,M.L),rnd.randrange(1,M.L); k,R=told(M.mul(M.B,a)),told(M.mul(M.B,r)); new.append((m,R+b32((r+hashed(R,k,m)*a)%M.L),k))
        batches.append(([m],[x[1] for x in new],[x[2] for x in new],0)); all_=new
    if kind==1:  # one key
        a=rnd.randrange(1,M.L); k=told(M.mul(M.B,a)); new=[]
        for m,_,_ in all_: r=rnd.randrange(1,M.L); R=told(M.mul(M.B,r)); new.append((m,R+b32((r+hashed(R,k,m)*a)%M.L),k))
        batches.append(([x[0] for x in new],[x[1] for x in new],[k],0)); all_=new
    batches.append((*map(list,zip(*all_)),0))
    for how in range(4):
        bad=list(all_)
        for _ in range(rnd.randrange(1,3)): j=rnd.randrange(n); bad[j]=[damaged,lambda c:cut(c,1),lambda c:cut(c,2)][rnd.randrange(3)](bad[j])
        lists=[*map(list,zip(*bad))]
        if how==3: lists[rnd.randrange(3)].append(b'extra')
        batches.append((*lists,None))
with_size=lambda b:len(b).to_bytes(2,'little')+b
data=b''.join(bytes([2,0,0,0])+with_size(m)+with_size(s)+with_size(k) for m,s,k,_ in ones); data2=b''.join(bytes([3,len(m),len(s),len(k)])+b''.join(map(with_size,m+s+k)) for m,s,k,_ in batches)
if sys.argv[1]=='save': open(sys.argv[3],'wb').write(data+data2); sys.exit()  # for `harness signatures`: save TESTDATA FILE SIGNATURES SEED
def asked(program,data): t=time.time(); out=subprocess.run([program],input=data,capture_output=True).stdout.decode().split(); return [int(x) for x in out],time.time()-t
def one(c): return M.verify(*c[:3])
def many(c): return M.batch(*c[:3])
bad=0
with mp.Pool(4) as pool:
    for name,cases,data,model in (('signatures',ones,data,one),('batches',batches,data2,many)):
        got,t=asked(sys.argv[1],data); assert len(got)==len(cases),(len(got),len(cases)); want=pool.map(model,cases,16)
        wrong=[(g,w,c) for g,w,c in zip(got,want,cases) if g!=w or c[3] is not None and c[3]!=g]; bad+=len(wrong)
        n=sum(g<2 for g in got) if name=='signatures' else sum(len(c[1]) for g,c in zip(got,cases) if g<2); print(name+':',len(cases),'cases',dict(sorted(collections.Counter(got).items())),'wrong:',len(wrong),wrong[:1],f'{t/n*1e6:.0f} us a signature')
        if sys.argv[3:]:
            other,s=asked(sys.argv[3],data); differ=sum(a!=b for a,b in zip(got,other))+abs(len(got)-len(other)); bad+=differ; print('  against cosmwasm-crypto:',differ,f'differ; it takes {s/n*1e6:.0f} us')
print('forms of points of small order:',len(odd)); sys.exit(bad>0)
