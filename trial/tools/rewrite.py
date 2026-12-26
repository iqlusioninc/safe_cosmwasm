"""rewrite(wasm, entry, blobs): every import becomes an internal stub that returns 0, and three
exports are added. zz_run copies the blobs into regions, calls the entry and returns its result's region;
zz_len(region) and zz_word(region, i) read that result. So any Wasm engine can run a contract without a host."""
import struct
def leb(b,p):
    r=s=0
    while True:
        x=b[p];p+=1;r|=(x&127)<<s;s+=7
        if x<128:return r,p
def u(n):
    o=b''
    while True:
        x=n&127;n>>=7
        if n:o+=bytes([x|128])
        else:return o+bytes([x])
def sg(n):
    n=n-(1<<32) if n>=1<<31 else n;o=b''
    while True:
        x=n&127;n>>=7
        if (n==0 and not x&64) or (n==-1 and x&64):return o+bytes([x])
        o+=bytes([x|128])
def s(t):return u(len(t))+t.encode()
def types(b):
    c,p=leb(b,0);out=[]
    for _ in range(c):
        assert b[p]==0x60;p+=1
        n,p=leb(b,p);a=b[p:p+n];p+=n
        n,p=leb(b,p);r=b[p:p+n];p+=n;out.append((a,r))
    return out
def rewrite(w,entry,blobs):
    p=8;S=[]
    while p<len(w):
        i=w[p];n,q=leb(w,p+1);S.append([i,w[q:q+n]]);p=q+n
    D={i:b for i,b in S if i}
    T=types(D[1]);nt=len(T)
    imps=[];b=D.get(2,b'\0');c,q=leb(b,0)
    for _ in range(c):
        l,q=leb(b,q);m=b[q:q+l].decode();q+=l
        l,q=leb(b,q);f=b[q:q+l].decode();q+=l
        assert b[q]==0;t,q=leb(b,q+1);imps.append((f,t))
    ex={};b=D[7];c,q=leb(b,0)
    for _ in range(c):
        l,q=leb(b,q);f=b[q:q+l].decode();q+=l;k=b[q];x,q=leb(b,q+1);ex[f]=(k,x)
    n0=len(imps);nf,q=leb(D[3],0);fsec=D[3][q:]
    nc,q=leb(D[10],0);csec=D[10][q:]
    stubs=b'';ftypes=b''
    for f,t in imps:
        r=T[t][1];ftypes+=u(t)
        # abort never returns
        body=b'\0'+(b'\0' if f=='abort' else b''.join({0x7f:b'\x41\0',0x7e:b'\x42\0'}[x] for x in r))+b'\x0b'
        stubs+=u(len(body))+body
    al=ex['allocate'][1];en=ex[entry][1];drv=n0+nf;wrd=drv+1
    d=b'\x01\x04\x7f'
    for k,x in enumerate(blobs):
        d+=b'\x41'+sg(len(x))+b'\x10'+u(al)+b'\x21'+u(k)
        j=0
        while j<len(x):
            if len(x)-j>=4:
                d+=b'\x20'+u(k)+b'\x28\0\0'+b'\x41'+sg(struct.unpack_from('<I',x,j)[0])+b'\x36\0'+u(j);j+=4
            else:
                d+=b'\x20'+u(k)+b'\x28\0\0'+b'\x41'+sg(x[j])+b'\x3a\0'+u(j);j+=1
        d+=b'\x20'+u(k)+b'\x41'+sg(len(x))+b'\x36\0\x08'
    d+=b''.join(b'\x20'+u(k) for k in range(len(blobs)))+b'\x10'+u(en)+b'\x0b'
    # zz_word(region, i): word i of the region's data
    wb=b'\0'+b'\x20\0\x28\0\0'+b'\x20\x01\x6a'+b'\x28\0\0'+b'\x0b'
    lb=b'\0'+b'\x20\0\x28\0\x08\x0b'
    T2=[(b'',b'\x7f'),(b'\x7f\x7f',b'\x7f'),(b'\x7f',b'\x7f')]
    new={1:u(nt+3)+D[1][leb(D[1],0)[1]:]+b''.join(b'\x60'+u(len(a))+a+u(len(r))+r for a,r in T2),
         3:u(n0+nf+3)+ftypes+fsec+u(nt)+u(nt+1)+u(nt+2),
         7:u(leb(D[7],0)[0]+3)+D[7][leb(D[7],0)[1]:]+s('zz_run')+b'\0'+u(drv)+s('zz_word')+b'\0'+u(wrd)+s('zz_len')+b'\0'+u(wrd+1),
         10:u(n0+nc+3)+stubs+csec+b''.join(u(len(x))+x for x in (d,wb,lb))}
    out=w[:8]
    for i,b in S:
        if i in(0,2):continue
        b=new.get(i,b);out+=bytes([i])+u(len(b))+b
    return out
