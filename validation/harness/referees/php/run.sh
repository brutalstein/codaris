# usage: run.sh <repo dir> <out.json>: the calls of a PHP project as PHPStan resolves them, its libraries left out
R=$(realpath $1); D=$(dirname $(realpath $0)); T=$(mktemp -d); export ORACLE_OUT=$T/raw
cat > $T/c.neon <<N
parameters:
  level: 0
  customRulesetUsed: true
  paths: [$R]
  tmpDir: $T/tmp
  reportUnmatchedIgnoredErrors: false
  excludePaths:
    analyse: [$R/vendor (?), $R/vendor-bin (?)]
services:
  - class: Oracle\Calls
    tags: [phpstan.rules.rule]
N
cd $D; php -d memory_limit=6G vendor/bin/phpstan analyse -c $T/c.neon -a vendor/autoload.php --no-progress --error-format=raw > $T/log 2>&1; tail -2 $T/log
python3 -I - $R $T/raw $2 <<'P'
import json,sys,os,re
root,raw,out=sys.argv[1:]; seen={}; 
fn={}
def rel(f): return f[len(root)+1:] if f and f.startswith(root+"/") else None
def func(f,name):
    # A plain function: PHPStan tells its file, the line is where it is written.
    if f not in fn:
        fn[f]={m[1].lower():i+1 for i,l in enumerate(open(f,errors="replace")) for m in [re.search(r"\bfunction\s+&?(\w+)\s*\(",l)] if m}
    return fn[f].get(name.rsplit("\\",1)[-1].lower())
for l in open(raw):
    f,line,name,to,frm=json.loads(l); f=rel(f)
    if not f: continue
    t=[]
    for x in to:
        if isinstance(x,list):
            r=rel(x[0])
            if not r: x="library"
            elif len(x)>2: x=[r,func(x[0],x[2]) or 0]
            else: x=[r,x[1]]
        if x not in t: t.append(x)
    k=(f,line,name)
    seen.setdefault(k,[]).append((t,frm))
sites=[]
for (f,line,name),all in seen.items():
    # A trait is analysed once for each class that uses it.
    for t,frm in ({json.dumps(a):a for a in all}).values():
        own=[x for x in t if isinstance(x,list)]
        if not t or "unknown" in t or "magic" in t: v="declared"
        elif len(t)==1: v=t[0]
        elif own: v=own
        else: v="library"
        sites.append([f,line,name,v,frm])
json.dump({"files":sorted({s[0] for s in sites}),"sites":sites},open(out,"w"))
from collections import Counter
print(len(sites),Counter("own" if isinstance(s[3],list) else s[3] for s in sites))
P
