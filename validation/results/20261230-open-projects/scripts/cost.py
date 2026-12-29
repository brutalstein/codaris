"""usage: cost.py <codaris> <repo>... : first index, unchanged index, first question, second question; seconds and peak MB."""
import sys,os,shutil,subprocess,resource,time,tempfile
from pathlib import Path
b=sys.argv[1]
def run(args,cwd,env):
    t=time.time(); p=subprocess.Popen(args,cwd=cwd,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    _,st,ru=os.wait4(p.pid,0); return f"{time.time()-t:.2f}s {ru.ru_maxrss//1024}MB{'' if st==0 else ' FAILED'}"
for r in sys.argv[2:]:
    d=tempfile.mkdtemp(); env=dict(os.environ,XDG_DATA_HOME=d); cwd=Path.home()/'bench/repos'/r
    out=[run([b,*a],cwd,env) for a in (['index'],['index'],['context','connection is not closed after a timeout','--budget','1200'],['locate','connection is not closed after a timeout'])]
    size=sum(f.stat().st_size for f in Path(d).rglob('*') if f.is_file())
    print(f"{r:24} {size/1e6:.0f}MB on disk  "+'  | '.join(out)); shutil.rmtree(d)
