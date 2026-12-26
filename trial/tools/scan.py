import sys,glob,gzip,os,hashlib,collections
def leb(b,p):
    r=s=0
    while True:
        x=b[p];p+=1;r|=(x&127)<<s;s+=7
        if x<128:return r,p
def scan(b):
    p=8;out=dict(imports=[],exports=[],funcs=0,mem=None,sections=[],code=0,start=False)
    while p<len(b):
        i=b[p];n,q=leb(b,p+1);e=q+n
        if i==2:
            c,q=leb(b,q)
            for _ in range(c):
                l,q=leb(b,q);m=b[q:q+l].decode();q+=l
                l,q=leb(b,q);f=b[q:q+l].decode();q+=l
                k=b[q];q+=1
                if k==0:_,q=leb(b,q)
                else:raise SystemExit('non-func import')
                out['imports'].append(m+'.'+f)
        elif i==3:out['funcs'],_=leb(b,q)
        elif i==5:
            c,q=leb(b,q);fl=b[q];mn,q=leb(b,q+1);out['mem']=(mn,leb(b,q)[0] if fl&1 else None)
        elif i==7:
            c,q=leb(b,q)
            for _ in range(c):
                l,q=leb(b,q);f=b[q:q+l].decode(errors='replace');q+=l+1;_,q=leb(b,q);out['exports'].append(f)
        elif i==8:out['start']=True
        elif i==10:out['code']=n
        elif i==12:out['sections'].append('datacount')
        p=e
    return out
seen=set();dst=sys.argv[1];allimp=collections.Counter()
for pat in sys.argv[2:]:
    for f in sorted(glob.glob(os.path.expanduser(pat),recursive=True)):
        if '/target/' in f:continue
        b=open(f,'rb').read()
        if b[:2]==b'\x1f\x8b':b=gzip.decompress(b)
        if b[:4]!=b'\0asm':continue
        h=hashlib.sha256(b).hexdigest()[:8]
        if h in seen:continue
        seen.add(h)
        try:o=scan(b)
        except Exception as e:print('ERR',f,e);continue
        if 'allocate' not in o['exports']:continue
        name=os.path.basename(f).split('.wasm')[0]+'-'+h
        open(f'{dst}/{name}.wasm','wb').write(b);allimp.update(o['imports'])
        iv=[x for x in o['exports'] if x.startswith('interface_version')]
        print(f"{name:42}{len(b)//1024:5}K funcs={o['funcs']:5} code={o['code']//1024:4}K mem={o['mem']} start={o['start']} {o['sections']} {iv} imports={len(o['imports'])}")
print(allimp)
