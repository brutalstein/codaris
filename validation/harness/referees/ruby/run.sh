#!/bin/bash
# usage: run.sh <repo folder> <out.json> <test glob> [include dirs]: runs each test file by itself with tracing on
R=$(readlink -f $1); OUT=$(readlink -f $2); GLOB=$3; INC=${4:--Ilib -Itest}; D=$(dirname $(readlink -f $0)); T=$(mktemp -d)
cd $R; ls $GLOB | CALLS_ROOT=$R CALLS_OUT=$T xargs -P4 -I{} timeout 100 ruby -r$D/trace.rb $INC {} > $T/log.txt 2>&1
tail -3 $T/log.txt | cut -c1-200
python3 - "$R" "$T" "$OUT" <<'P'
import sys,glob,json,os
root,t,out=sys.argv[1]+"/",sys.argv[2],sys.argv[3]; rows=set()
for f in glob.glob(t+"/*.tsv"): rows|={l for l in open(f,errors="replace").read().split("\n") if l}
sites=[]
for r in sorted(rows):
    f,l,n,own,callee=r.split("\t"); f=f.replace(root,"",1)
    to="library"
    if own!="library": p,ln=own.rsplit(":",1); to=[p.replace(root,"",1),int(ln),n]
    sites.append([f,int(l),callee,to,n])
json.dump({"files":sorted({s[0] for s in sites}),"sites":sites,"errors":[]},open(out,"w")); print(len(sites),sum(s[3]!="library" for s in sites))
P
