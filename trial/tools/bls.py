"""bls.py PROGRAM REFERENCE [CASES] [SEED]: the program on sums of points of BLS12-381's G1 against REFERENCE, the program in signatures/reference, which asks cosmwasm-crypto."""
import collections, random, subprocess, sys, time
P=0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab; R=0x73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000001; H=0x396c8c005555e1568c00aaab0000aaab
G=(0x17f1d3a73197d7942695638c4fa9ac0fc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb,0x08b3f481e3aaa0f1a09e30ed741d8ae4fcf5e095d5d00af600db18cb2c04b3edd03cc744a2888ae40caa232946c5e7e1)
count,seed=[int(x) for x in sys.argv[3:]]+[400,5][len(sys.argv[3:]):]; rnd=random.Random(seed)
def add(p,q):
    if not p: return q
    if not q: return p
    if p[0]==q[0]:
        if (p[1]+q[1])%P==0: return None
        l=3*p[0]*p[0]*pow(2*p[1],-1,P)
    else: l=(q[1]-p[1])*pow(q[0]-p[0],-1,P)
    x=(l*l-p[0]-q[0])%P; return x,(l*(p[0]-x)-p[1])%P
def mul(p,k):
    o=None
    for b in bin(k)[2:] if k else '':
        o=add(o,o)
        if b=='1': o=add(o,p)
    return o
def told(p,flip=0):
    if not p: return bytes([192])+bytes(47)
    return ((4|(p[1]>(P-1)//2)^flip)<<381|p[0]).to_bytes(48,'big')
def lifted(x): y2=(x**3+4)%P; y=pow(y2,(P+1)//4,P); return (x,y) if y*y%P==y2 else None
def anywhere():
    while True:
        p=lifted(rnd.randrange(P))
        if p: return p
some=[G]
while len(some)<60: some.append(mul(G,rnd.randrange(1,R)))
for _ in range(20): some.append(mul(anywhere(),H))
nil=told(None); bad=[told(anywhere()) for _ in range(12)]+[told(mul(anywhere(),R)) for _ in range(12)]  # on the curve, not in G1; and of small order
bad+=[told((0,2)),told((0,P-2)),bytes(48),bytes([224])+bytes(47),bytes([192])+bytes(46)+b'\1',bytes([193])+bytes(47),bytes([64])+bytes(47),b'\xff'*48,told(some[3])[:0]+bytes([told(some[3])[0]&127])+told(some[3])[1:],
  bytes([told(some[3])[0]|64])+told(some[3])[1:]]+[(4<<381|x).to_bytes(48,'big') for x in (P,P-1,P+1,P+G[0]) if x<2**381]+[(4<<381|G[0]+P).to_bytes(48,'big')]
def damaged(b): b=bytearray(b); b[rnd.randrange(48)]^=1<<rnd.randrange(8); return bytes(b)
cases=[b'']+[b'x'*n for n in (1,47,49,95)]+[nil,nil*3]+bad
for _ in range(count):
    n=rnd.choice([1,1,1,2,2,3,5,9]); ps=[rnd.choice(some+[None]) for _ in range(n)]; row=[told(p) for p in ps]; k=rnd.randrange(9)
    if k==0: row.append(told(ps[0]))
    if k==1: row.append(told(ps[0],1) if ps[0] else nil)
    if k==2: row=[told(ps[0]),told(ps[0],1) if ps[0] else nil]
    if k==3: j=rnd.randrange(len(row)); row[j]=damaged(row[j])
    if k==4: row[rnd.randrange(len(row))]=rnd.choice(bad)
    if k==5: row.append(row[0][:rnd.randrange(1,48)])
    cases.append(b''.join(row))
data=b''.join(bytes([4])+len(c).to_bytes(3,'little')+c for c in cases)
if sys.argv[1]=='save': open(sys.argv[2],'wb').write(data); sys.exit()
def asked(program,data): t=time.time(); return subprocess.run([program],input=data,capture_output=True).stdout.decode().split(),time.time()-t
got,t=asked(sys.argv[1],data); want,s=asked(sys.argv[2],data); wrong=[(g,w,c.hex()) for g,w,c in zip(got,want,cases) if g!=w]; points=sum(len(c)//48 for c in cases)
print(len(cases),'sums',dict(collections.Counter(g if len(g)<9 else 'a point' for g in got)),'differ:',len(wrong)+abs(len(got)-len(want)),wrong[:2],f'{t/points*1e6:.0f} us a point, cosmwasm-crypto {s/points*1e6:.0f}'); sys.exit(got!=want)
