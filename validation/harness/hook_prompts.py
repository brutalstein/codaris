"""Offline: which prompts make `codaris hook prompt` add context?

    python validation/harness/hook_prompts.py --codaris PATH --repos DIR [--index DIR]

Ordinary prompts name no code and should add nothing. For each project, prompts that do
name one of its definitions in plain words should add it.
"""
import argparse
import json
import os
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ORDINARY = """devam et
evet, commit at ve pushla
tamam şimdi testleri çalıştır ve sonucu söyle
bu değişikliği daha basit yaz
kullanıcı girişinde authentication hatası var, düzelt
performance neden düştü, araştır
Please continue with the implementation and update the documentation
Can you explain the difference between these two approaches?
fix the failing tests in the repository
make a new component for the settings page, similar to the existing one
what is the performance impact of this change?
refactor this to be simpler and add validation
add pagination and better error messages
does the configuration support multiple environments?
write a description for the pull request
improve the exception handling around the connection
the response should include the original parameters
use the existing serializer instead of a new dependency
why is the operation so slow on Windows?
remove the deprecated arguments and their documentation
the transaction must finish before the application exits
check whether the permission is granted to anonymous visitors
add a middleware that measures the duration of each request
rename the variable to something more descriptive
make the background colour configurable
Generate the changelog for the next version
the previous solution was better, go back to it
compress the response when the client supports streaming
is there a template for the registration form?
split this into separate functions and add comments""".splitlines()

NAMED = {
    "requests": [("who calls dispatch_hook", "dispatch_hook"), ("what does the Session class do", "Session"),
                 ("callers of extract_cookies_to_jar", "extract_cookies_to_jar")],
    "hono": [("who calls compose", "compose"), ("explain the RegExpRouter class", "RegExpRouter")],
    "django": [("who calls make_password", "make_password"), ("how does the Paginator class work", "Paginator"),
               ("where is URLResolver used", "URLResolver")],
    "cargo": [("what goes into Fingerprint", "Fingerprint"), ("who constructs JobQueue", "JobQueue")],
    "sklearn": [("who calls check_array", "check_array"), ("how does ColumnTransformer order its output", "ColumnTransformer")],
}


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--codaris", required=True)
    parser.add_argument("--repos", type=Path, required=True)
    parser.add_argument("--index", type=Path, help="keep the index here")
    args = parser.parse_args()
    index = args.index or Path(tempfile.mkdtemp())
    index.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, LOCALAPPDATA=str(index))

    def ask(event: str, repo: str, prompt: str = "") -> str:
        data = json.dumps({"cwd": str((args.repos / repo).resolve()), "prompt": prompt})
        out = subprocess.run([args.codaris, "hook", event], input=data, env=env, capture_output=True,
                             text=True, encoding="utf-8", timeout=120).stdout
        return json.loads(out)["hookSpecificOutput"]["additionalContext"] if out else ""

    added = total = found = named = 0
    for repo, prompts in NAMED.items():
        ask("session-start", repo)
        with ThreadPoolExecutor(4) as pool:
            quiet = list(pool.map(lambda prompt: ask("prompt", repo, prompt), ORDINARY))
            loud = list(pool.map(lambda case: ask("prompt", repo, case[0]), prompts))
        for prompt, text in zip(ORDINARY, quiet):
            total += 1
            if text:
                added += 1
                print(f"{repo}: added {len(text)} characters to {prompt!r}")
        for (prompt, name), text in zip(prompts, loud):
            named += 1
            found += name in text
            if name not in text:
                print(f"{repo}: nothing about {name} for {prompt!r}")
    print(f"ordinary prompts with context: {added}/{total}; named definitions shown: {found}/{named}")


if __name__ == "__main__":
    main()
