# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
"""specs/Edwards.antt and specs/Eddsa.antt in Python, for the tests."""
import hashlib
P=57896044618658097711785492504343953926634992332820282019728792003956564819949; L=7237005577332262213973186563042994240857116359379907606001950938285454250989; DD=37095705934669439343138083508754565189542113879843219016388785533085940283555; I=19681161376707505956807079304988542015446066515923890162744021073123829784752
B=(15112221349535400772501151409588531511454012693041857206046113283949847762202,46316835694926478169428394003475163141307993866256225615783033603165251855960,1,46827403850823179245072216630277197565144205554125654976674165829533817101731); O=(0,1,1,0)
t=lambda a,b:a*b%P; s=lambda a,b:(a+b)%P; m=lambda a,b:(a+P-b)%P
def add(p,q):
    a=t(m(p[1],p[0]),m(q[1],q[0])); b=t(s(p[1],p[0]),s(q[1],q[0])); c=t(t(p[3],s(DD,DD)),q[3]); e=t(s(p[2],p[2]),q[2]); f=m(b,a); g=m(e,c); h=s(e,c); i=s(b,a)
    return t(f,g),t(h,i),t(g,h),t(f,i)
def opposite(p): return m(0,p[0]),p[1],p[2],m(0,p[3])
def mul(p,n):
    o=O
    for b in bin(n)[2:]:
        o=add(o,o)
        if b=='1': o=add(o,p)
    return o
def decode(n):
    y=n%2**255%P; yy=t(y,y); u=m(yy,1); v=s(t(DD,yy),1); v3=t(t(v,v),v); first=t(t(u,v3),pow(t(t(u,v3),t(t(v,v),t(v,v))),(P-5)//8,P))
    x=first if t(v,t(first,first))==u else t(first,I)
    x=x if x%2==n>>255 else m(0,x)
    return (x,y,1,t(x,y)) if t(v,t(x,x))==u else None
le=lambda b:int.from_bytes(b,'little')
def verify(msg,sig,key):
    if len(sig)!=64: return 4
    if len(key)!=32: return 5
    a=decode(le(key)); r=decode(le(sig[:32])); S=le(sig[32:])
    if a is None or r is None or S>=L: return 1
    k=le(hashlib.sha512(sig[:32]+key+msg).digest())%L
    w=add(add(mul(B,S),mul(opposite(a),k)),opposite(r))
    for _ in range(3): w=add(w,w)
    return 0 if w[0]==0 and w[1]==w[2] else 1
def batch(messages,sigs,keys):
    m,s,k=len(messages),len(sigs),len(keys)
    if not(m==s==k or m==1 and k==s or k==1 and m==s): return 7
    code=0
    for i in range(s):
        c=verify(messages[0 if m==1 else i],sigs[i],keys[0 if k==1 else i])
        if c>1: return c
        code|=c
    return code
