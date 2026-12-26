"""compare.py WORK VARUN_TOOLS HARNESS: runs WORK/vectors.txt (from `harness vm`) in the Rattle runtime and in wasmi.
WORK also needs contracts/ (from scan.py) and jail/run, the static runner, which gets an empty root and no network."""
import sys,subprocess,time,struct,collections,concurrent.futures as cf,os
s=sys.argv[1];sys.path[:0]=[s+'/evaltools',sys.argv[2]];import rewrite as R,wasmjob as W
J=['unshare','-Urnpf','--root='+s+'/jail','/run'];os.makedirs(s+'/patched',exist_ok=True)
def job(m,calls):
    t=time.perf_counter()
    p=subprocess.run(J,input=W.job(m,calls,cap=512,start_fuel=1),capture_output=True,timeout=100)
    return p.stdout.decode(errors='replace').split('\n')[1:-1] or [p.stdout.decode()+f'rc={p.returncode}'],time.perf_counter()-t
def go(l):
    n,entry,e,i,m,want,us,gas=l.split()
    try:w=R.rewrite(open(f'{s}/contracts/{n}.wasm','rb').read(),entry,[bytes.fromhex(x) for x in(e,i,m)])
    except Exception as x:return n,entry,want,'rewrite:'+repr(x),0,0,us,'',0
    f=f'{s}/patched/{n}-{entry}.wasm';open(f,'wb').write(w)
    F=2**62;run=('invoke','zz_run',[],F)
    _,base=job(w,[('invoke','zz_len',[(0x7f,0)],F)])
    o,t=job(w,[run])
    if o[0].startswith('ok i32:'):
        r=int(o[0][7:]);o2,_=job(w,[run,('invoke','zz_len',[(0x7f,r)],F)]);k=int(o2[1][7:])
        o3,_=job(w,[run]+[('invoke','zz_word',[(0x7f,r),(0x7f,a)],F) for a in range(0,k,4)])
        got=b''.join(struct.pack('<I',int(x[7:])) for x in o3[1:])[:k].hex()
    else:got=o[0]
    p=subprocess.run([sys.argv[3],'wasmi',f],capture_output=True,text=True);z=(p.stdout.split() or ['fail:'+p.stderr[-150:],0])
    return n,entry,want,got,t-base,base,us,z[0],int(z[1] if len(z)>1 else 0)
L=open(s+'/vectors.txt').read().splitlines();c=collections.Counter()
with cf.ThreadPoolExecutor(6) as ex:
    for n,e,want,got,t,base,us,wi,wus in ex.map(go,L):
        v='MATCH' if got==want else 'both-fail' if want=='error' and got.startswith('trap') else 'DIFF'
        c[v,'wasmi '+('match' if wi==want else 'fail' if wi.startswith(('trap','fail')) else 'diff')]+=1
        print(f"{v:9} {n[:34]:34} {e:11} load={base*1e3:6.0f}ms rattle={t*1e3:8.1f}ms wasmi={wus/1e3:7.2f}ms wasmer={int(us)/1e3:7.2f}ms",'' if v=='MATCH' else '\n     want '+(bytes.fromhex(want).decode()[:150] if want!='error' else want)+'\n     got  '+(bytes.fromhex(got).decode(errors='replace')[:150] if got[:2]=='7b' else got[:150]))
print(c)
