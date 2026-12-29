"""End to end: `codaris trace callers <path:line>` against the compiler's callers. usage: callers_cli.py <codaris> <n> <repo>...
Next to it: every line where the name is followed by a bracket, as a text search gives it."""
import sys,json,random,subprocess,os,collections,re,time,tempfile,shutil
from pathlib import Path
B=Path.home()/'bench'; b,n=sys.argv[1],int(sys.argv[2]); tot=collections.Counter()
for r in sys.argv[3:]:
    o=json.load(open(B/'oracle'/(r+'.json'))); native='units' in o; root=B/'repos'/r; files=set(o['files']); texts={}
    def rows(f):
        if f not in texts: texts[f]=(root/f).read_text(errors='replace').split('\n')
        return texts[f]
    true=collections.defaultdict(set)
    for f,l,name,to,frm in o['sites']:
        ts=to if to and isinstance(to,list) and isinstance(to[0],(list,type(None))) else [to]
        ts=[t for t in ts if isinstance(t,list) and len(t)>2 and not t[0].startswith('../')]
        if len(ts)!=1 or not re.match(r'\w+$',name) or name!=ts[0][2].split('<')[0]: continue
        if native and not re.search(r'\b'+name+r'\s*[(<{]',' '.join(rows(f)[l-1:l+1])): continue
        true[(ts[0][0],ts[0][1],name)].add((f,l))
    pick=random.Random(5).sample(sorted(true),min(n,len(true))); c=collections.Counter(); took=[]
    data=tempfile.mkdtemp(); env=dict(os.environ,XDG_DATA_HOME=data); subprocess.run([b,'index'],cwd=root,env=env,capture_output=True)
    by=collections.defaultdict(set)
    for f in files:
        for i,t in enumerate(rows(f),1):
            for w in re.findall(r'\b(\w+)\s*(?:<[^<>()]*>)?\s*[({]',t): by[w].add((f,i))
    for key in pick:
        t=time.time(); p=subprocess.run([b,'trace','callers',f'{key[0]}:{key[1]}','--json','--limit','5000'],cwd=root,env=env,capture_output=True,text=True); took.append(time.time()-t)
        if p.returncode: c['failed']+=1; got=set(); maybe=set()
        else:
            j=json.loads(p.stdout); rs=j.get('rows') or []
            got={(x['path'],x['line']) for x in rs if x.get('tier')=='inferred' and x['path'] in files}
            wide={(x['path'],x['line']) for x in rs if x.get('tier') in('inferred','possible') and x['path'] in files}
            c['whit']+=sum(any((x[0],x[1]+d) in wide for d in(0,1,-1)) for x in true[key])
        want=true[key]; g=by[key[2]]-{(key[0],key[1])}
        if native: got={x for x in got if re.search(r'\b'+key[2]+r'\s*[(<{]',' '.join(rows(x[0])[x[1]-1:x[1]+1]))}
        if os.environ.get('SHOW'):
            want=true[key]; extra=sorted(x for x in got if x not in want)[:3]
            miss=sorted(x for x in want if x not in got)[:3]
            if len(miss): print('MISS',key,len(got),len(want),miss,rows(miss[0][0])[miss[0][1]-1].strip()[:100],'|',(p.stdout[:0] or p.stderr[:80]), [(d.get('name'),d.get('line')) for d in (j.get('asked') or j.get('definitions') or [])][:4])
            if extra: print('EXTRA',key,len(got),len(want),extra,rows(extra[0][0])[extra[0][1]-1].strip()[:110])
        near=lambda s,x:x in s or (x[0],x[1]+1) in s or (x[0],x[1]-1) in s
        c['want']+=len(want); c['got']+=len(got); c['hit']+=sum(near(got,x) for x in want); c['ok']+=sum(near(want,x) for x in got)
        c['ggot']+=len(g); c['ghit']+=sum(near(g,x) for x in want); c['gok']+=sum(near(want,x) for x in g)
    shutil.rmtree(data); tot+=c
    def line(c): 
        f=lambda h,w,k,g:(lambda R,P:f"recall {100*R:5.1f} precision {100*P:5.1f} F1 {200*R*P/max(R+P,1e-9):5.1f}")(h/max(w,1),k/max(g,1))
        return f(c['hit'],c['want'],c['ok'],c['got'])+f" (with possible: {100*c['whit']/max(c['want'],1):.1f} recall)"+'   | text search '+f(c['ghit'],c['want'],c['gok'],c['ggot'])
    took.sort(); print(f"{r:28} {len(pick)} asked, {c['failed']} failed  {line(c)}  p50 {took[len(took)//2]:.2f}s p95 {took[int(len(took)*.95)]:.2f}s",flush=True)
print('all',line(tot))
