"""bls.py PROGRAM REFERENCE [CASES] [SEED]: the program on sums of points of BLS12-381's G1 and G2 against REFERENCE, the program in signatures/reference, which asks cosmwasm-crypto."""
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
cases=[(4,c) for c in cases]

# G2: coordinates are pairs (a, b) for a + b u.
def m2(a,b): return (a[0]*b[0]-a[1]*b[1])%P,(a[0]*b[1]+a[1]*b[0])%P
def s2(a,b,k=1): return (a[0]+k*b[0])%P,(a[1]+k*b[1])%P
def i2(a): d=pow(a[0]*a[0]+a[1]*a[1],-1,P); return a[0]*d%P,-a[1]*d%P
def add2(p,q):
    if not p: return q
    if not q: return p
    if p[0]==q[0]:
        if s2(p[1],q[1])==(0,0): return None
        l=m2(m2((3,0),m2(p[0],p[0])),i2(s2(p[1],p[1])))
    else: l=m2(s2(q[1],p[1],-1),i2(s2(q[0],p[0],-1)))
    x=s2(s2(m2(l,l),p[0],-1),q[0],-1); return x,s2(m2(l,s2(p[0],x,-1)),p[1],-1)
def mul2(p,k):
    o=None
    for b in bin(k)[2:] if k else '':
        o=add2(o,o)
        if b=='1': o=add2(o,p)
    return o
def pow2(a,n):
    o=(1,0)
    for b in bin(n)[2:]:
        o=m2(o,o)
        if b=='1': o=m2(o,a)
    return o
def lifted2(x):
    a=s2(m2(x,m2(x,x)),(4,4)); f=pow2(a,(P-3)//4); near=m2(f,a); off=s2((1,0),m2(f,near)); y=(-near[1]%P,near[0]) if off==(0,0) else m2(pow2(off,(P-1)//2),near)
    return (x,y) if m2(y,y)==a else None
def larger(y): return y[1]>(P-1)//2 if y[1] else y[0]>(P-1)//2
def told2(p,flip=0): return ((4|larger(p[1])^flip)<<381|p[0][1]).to_bytes(48,'big')+p[0][0].to_bytes(48,'big') if p else bytes([192])+bytes(95)
def anywhere2(real=None):
    while True:
        p=lifted2((rnd.randrange(P),rnd.randrange(P)) if real is None else (rnd.randrange(P),0) if real else (0,rnd.randrange(P)))
        if p: return p
N=15132376222941642752; H2=(N**8+4*N**7+5*N**6-4*N**4-6*N**3-4*N**2+4*N+13)//9
some=[mul2(anywhere2(),H2) for _ in range(6)]
while len(some)<60: some.append(add2(mul2(rnd.choice(some[:6]),rnd.randrange(1,2**40)),rnd.choice(some)))
nil=told2(None); order=mul2(anywhere2(),R)  # outside G2: anywhere on the curve, of small order, and with a coordinate that is a plain number
bad=[told2(anywhere2()) for _ in range(8)]+[told2(anywhere2(k)) for k in (0,0,0,1,1,1)]+[told2(mul2(order,H2//q)) for q in (13,23,2713,11953,262069)]+[told2(order)]
one=told2(some[3]); high,low=int.from_bytes(one[:48],'big'),int.from_bytes(one[48:],'big')
bad+=[bytes(96),bytes([224])+bytes(95),bytes([192])+bytes(94)+b'\1',bytes([193])+bytes(95),bytes([192])+b'\xff'*95,bytes([64])+bytes(95),b'\xff'*96,bytes([one[0]&127])+one[1:],bytes([one[0]|64])+one[1:],one[:48]+(low+P).to_bytes(48,'big'),one[:48]+(low|1<<383).to_bytes(48,'big'),
  one[:48]+P.to_bytes(48,'big'),(4<<381|P).to_bytes(48,'big')+one[48:],one[48:]+one[:48],(4<<381|high%2**381+P).to_bytes(48,'big')+one[48:] if high%2**381+P<2**381 else bytes([one[0]^32])+one[1:]]
def damaged2(b): b=bytearray(b); b[rnd.randrange(96)]^=1<<rnd.randrange(8); return bytes(b)
cases+=[(5,c) for c in [b'']+[b'x'*n for n in (1,48,95,97,144)]+[nil,nil*3]+bad]
for _ in range(count):
    n=rnd.choice([1,1,1,2,2,3,5]); ps=[rnd.choice(some+[None]) for _ in range(n)]; row=[told2(p) for p in ps]; k=rnd.randrange(9)
    if k==0: row.append(row[0])
    if k==1: row.append(told2(ps[0],1) if ps[0] else nil)
    if k==2: row=[told2(ps[0]),told2(ps[0],1) if ps[0] else nil]
    if k==3: j=rnd.randrange(len(row)); row[j]=damaged2(row[j])
    if k==4: row[rnd.randrange(len(row))]=rnd.choice(bad)
    if k==5: row.append(row[0][:rnd.randrange(1,96)])
    cases.append((5,b''.join(row)))
def all_of(cases): return b''.join(bytes([kind])+len(c).to_bytes(3,'little')+c for kind,c in cases)
if sys.argv[1]=='save': open(sys.argv[2],'wb').write(all_of(cases)); sys.exit()
def asked(program,data): t=time.time(); return subprocess.run([program],input=data,capture_output=True).stdout.decode().split(),time.time()-t
bad=0
for kind,size in ((4,48),(5,96)):
    these=[c for c in cases if c[0]==kind]; data=all_of(these); points=sum(len(c)//size for _,c in these)
    got,t=asked(sys.argv[1],data); want,s=asked(sys.argv[2],data); wrong=[(g,w,c.hex()) for g,w,(_,c) in zip(got,want,these) if g!=w]; bad+=got!=want
    print(f'G{kind-3}:',len(these),'sums',dict(collections.Counter(g if len(g)<9 else 'a point' for g in got)),'differ:',len(wrong)+abs(len(got)-len(want)),wrong[:2],f'{t/points*1e6:.0f} us a point, cosmwasm-crypto {s/points*1e6:.0f}')
sys.exit(bad)
