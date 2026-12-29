import json,subprocess,os,sys,shutil
C,name,n=sys.argv[1],sys.argv[2],int(sys.argv[3])
rows=json.load(open(f'{os.path.expanduser("~")}/bench/pairs/{name}.json'))[:n]
tree=f'/tmp/corr-{name}'; data=tree+'-data'
shutil.rmtree(data,ignore_errors=True)
if not os.path.exists(tree): subprocess.run(['git','clone','-q','--shared','--no-checkout',f'{os.path.expanduser("~")}/bench/repos/{name}',tree])
env=dict(os.environ,XDG_DATA_HOME=data)
run=lambda *a:subprocess.run([C,*a],cwd=tree,capture_output=True,text=True,env=env)
for i,r in enumerate(rows):
    subprocess.run(['git','-C',tree,'checkout','-qf',r['base']]); subprocess.run(['git','-C',tree,'clean','-qfdx'])
    x=run('index'); y=run('context',r['title']); z=run('index-check')
    print(i,r['base'][:8],x.returncode,x.stdout.strip()[-90:],x.stderr.strip()[-90:],'| ctx',y.returncode,y.stderr.strip()[-60:],'| check',z.returncode,(z.stdout+z.stderr).strip()[:200])
