"""What a client sees that starts the server where Antigravity does. usage: ag.py <codaris> <project>"""
import asyncio, sys, os
from pathlib import Path
from mcp import Client, StdioServerParameters
from mcp.client.stdio import stdio_client
import mcp.types as T
exe, project = sys.argv[1], sys.argv[2]
home = "/tmp/ag/home"; os.makedirs(home, exist_ok=True)
async def one(cwd, mode, roots, args, extra):
    async def give(ctx): return T.ListRootsResult(roots=[T.Root(uri=Path(project).as_uri())])
    kw = {"list_roots_callback": give} if roots else {}
    env = {"HOME": home, "PATH": os.environ["PATH"], "XDG_DATA_HOME": "/tmp/ag/data"}
    p = StdioServerParameters(command=exe, args=["mcp", *extra], cwd=cwd, env=env)
    async with Client(stdio_client(p, errlog=open("/tmp/ag/err.log", "a")), mode=mode, **kw) as c:
        n = len((await c.list_tools()).tools)
        r = await c.call_tool("codaris_context", {"task": "Where is LineRanges defined?", **args})
        t = r.content[0].text.replace("\n", " ")
        return f"{n} tools; found={'src/line_range.rs' in t}; {t[:170]}"
async def main():
    for name, cwd, roots, args, extra in [("home, no roots", home, False, {}, []), ("/, no roots", "/", False, {}, []), ("home, client tells open folder", home, True, {}, []),
            ("home, model names project", home, False, {"project": project}, []), ("home, --project", home, False, {}, ["--project", project]), ("started in the project", project, False, {}, [])]:
        for mode in ("auto", "legacy"):
            try: out = await asyncio.wait_for(one(cwd, mode, roots, args, extra), 60)
            except BaseException as e:
                while getattr(e, "exceptions", None): e = e.exceptions[0]
                out = "FAILED " + type(e).__name__ + " " + str(e).replace("\n", " ")[:160]
            print(f"{name:32}{mode:7} {out}")
asyncio.run(main())
