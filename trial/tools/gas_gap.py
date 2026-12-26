"""gas_gap.py WORK RUNNER: compares gas in cosmwasm-vm with the fuel and gas that RUNNER, built from gas_probe.py, counts.
WORK holds contracts/, drive/contracts/, and in gas/ the output of `harness seq`, `drive` and `vm` as seq.txt, drive.txt, vm.txt."""
import collections, concurrent.futures as cf, os, shutil, statistics, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import job, parse
d, runner = sys.argv[1] + '/', sys.argv[2]
jail=tempfile.mkdtemp(); shutil.copy(runner,jail+'/run'); os.chmod(jail+'/run',0o755)
W={}
def wasm(p):
    if p not in W: W[p]=open(p,'rb').read()
    return W[p]
def one(x):
    kind,l=x; f=l.split(' ')
    if kind=='vm':
        name,entry,env,info,msg,out,us,gas=f; args=[env,info,msg]; before='-'; chain='-'; ext='?'; step='0'; p=d+'contracts/'
    else:
        name,step,entry,a,before,after,out,chain,gas,ext=f; args=a.split(','); p=d+('contracts/' if kind=='seq' else 'drive/contracts/')
    r=subprocess.run(['unshare','-Urnpf','--root='+jail,'/run'],input=job(wasm(p+name+'.wasm'),entry,[bytes.fromhex(z) for z in args],parse(before),read_only=entry=='query',answers=parse(chain)),capture_output=True,timeout=110)
    L=r.stdout.decode().splitlines(); g={z.split()[0]:list(map(int,z.split()[1:])) for z in L if z.startswith('#')}
    res=[z for z in L[1:] if not z.startswith('#')]
    got=res[0] if res else f'rc={r.returncode}'
    same=got=='ok '+out or (out=='error' and got.startswith('trap'))
    return dict(kind=kind,name=name,step=step,entry=entry,vm=int(gas),out=out[:60],got=got[:80],same=same,all=g.get('#all'),main=g.get('#main'))
rows=[(k,l) for k in('seq','drive','vm') for l in open(d+f'gas/{k}.txt').read().splitlines()]
with cf.ThreadPoolExecutor(6) as p: R=list(p.map(one,rows))
shutil.rmtree(jail)
for k in('seq','drive','vm'):
    Q=[r for r in R if r['kind']==k]
    c=collections.Counter()
    for r in Q:
        ok=r['out']!='error'
        c[('ok' if ok else 'error'),'reply same' if r['same'] else 'reply DIFFERS','gas exact' if r['all'] and r['all'][0]==r['vm'] else 'gas off']+=1
    print(k,dict(c))
    x=[r['vm']/r['all'][1] for r in Q if r['all']]
    print('   gas per unit of fuel: %.0f to %.0f, median %.0f' % (min(x), max(x), statistics.median(x)))
    for r in [r for r in Q if not r['all'] or r['all'][0]!=r['vm']][:7]: print('   ',r['name'],r['step'],r['entry'],'vm',r['vm'],'model',r['all'],'diff',r['all'] and r['all'][0]-r['vm'],r['out'][:20],r['got'][:50])
