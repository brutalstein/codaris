#!/usr/bin/env python3
"""Real Claude Code sessions with and without the Codaris hooks, on the same tasks.

Each session gets a fresh copy of a pinned public project and only Read, Grep, Glob and
Edit. Arms differ in the hooks registered through --settings and in nothing else. This
starts live model sessions on the signed-in account; it runs only with --enable-live.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import random
import re
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path

# An arm is `name` or `name=path-to-codaris`. The name decides which hooks are registered:
# `none` none, `prompt-only` the prompt hook alone, anything else the map and the prompt hook.
def events_of(arm: str) -> list[str]:
    if arm == "none":
        return []
    return ["UserPromptSubmit"] if arm == "prompt-only" else ["SessionStart", "UserPromptSubmit"]


EVENTS = {"SessionStart": "session-start", "UserPromptSubmit": "prompt"}


def settings(events: list[str], codaris: Path, log: Path) -> str:
    hooks = {}
    for event in events:
        script = '"$0" hook "$1" | tee -a "$2"'
        handler = {"type": "command", "command": "bash", "timeout": 60,
                   "args": ["-c", script, str(codaris), EVENTS[event], str(log)]}
        group = {"hooks": [handler]}
        if event == "SessionStart":
            group["matcher"] = "startup|clear|compact"
        hooks[event] = [group]
    return json.dumps({"hooks": hooks})


def session(task: dict, arm: str, model: str, rep: int, args: argparse.Namespace) -> dict:
    name = f"{task['id']}-{arm}-{model}-{rep}"
    box = args.work / name
    shutil.rmtree(box, ignore_errors=True)
    project = box / task["repo"]
    shutil.copytree(args.repos / task["repo"], project, symlinks=True)
    if broken := task.get("break"):
        path = project / broken["file"]
        text = path.read_text(encoding="utf-8")
        assert text.count(broken["from"]) == 1, (task["id"], "mutation does not apply")
        path.write_text(text.replace(broken["from"], broken["to"]), encoding="utf-8")
    log = box / "hooks.jsonl"
    log.touch()
    env = dict(os.environ, LOCALAPPDATA=str(box / "state"))
    codaris = args.arms.get(arm)
    prompts = task.get("prompts") or [task["prompt"]]
    conversation = str(uuid.uuid4())
    tools: dict[str, int] = {}
    usage: dict[str, int] = {}
    answers, cost, turns, failed = [], 0.0, 0, False
    started = time.monotonic()
    for number, prompt in enumerate(prompts):
        command = ["claude", "-p", prompt, "--model", model, "--output-format", "stream-json", "--verbose",
                   "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands",
                   "--tools", "Read,Grep,Glob,Edit", "--permission-mode", "acceptEdits",
                   "--max-budget-usd", "1", "--settings", settings(events_of(arm), codaris, log),
                   "--session-id" if number == 0 else "--resume", conversation]
        done = subprocess.run(command, cwd=project, env=env, capture_output=True, text=True,
                              stdin=subprocess.DEVNULL, timeout=600)
        with (box / "stream.jsonl").open("a", encoding="utf-8") as stream:
            stream.write(done.stdout)
        events = [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]
        result = next((e for e in reversed(events) if e.get("type") == "result"), {})
        for event in events:
            if event.get("type") == "assistant":
                for block in event["message"].get("content", []):
                    if block.get("type") == "tool_use":
                        tools[block["name"]] = tools.get(block["name"], 0) + 1
        # Cost and model usage of a resumed conversation count from its start: keep the last.
        usage = {key: sum(model.get(key, 0) for model in result.get("modelUsage", {}).values())
                 for key in ("inputTokens", "outputTokens", "cacheReadInputTokens",
                             "cacheCreationInputTokens")}
        answers.append(result.get("result") or "")
        cost = result.get("total_cost_usd") or cost
        turns += result.get("num_turns") or 0
        failed = failed or bool(result.get("is_error", True))
    seconds = time.monotonic() - started
    if "test" in task:
        test_env = dict(os.environ, CARGO_TARGET_DIR=str(args.work / "target"))
        passed = subprocess.run(task["test"], cwd=project, env=test_env, capture_output=True,
                                timeout=900).returncode == 0
        right = [passed]
    else:
        expected = task.get("expects") or [task["expect"]]
        right = [all(re.search(rf"(?<![A-Za-z0-9_]){re.escape(word)}(?![A-Za-z0-9_])", answer)
                     for word in words) for words, answer in zip(expected, answers)]
        passed = all(right)
    injected = [json.loads(line)["hookSpecificOutput"] for line in log.read_text().splitlines() if line]
    row = {"task": task["id"], "kind": task["kind"], "repo": task["repo"], "arm": arm, "model": model,
           "rep": rep, "passed": passed, "right": sum(right), "questions": len(right), "error": failed,
           "tool_calls": sum(tools.values()), "tools": tools, "turns": turns,
           "tokens": sum(usage.values()), **usage, "cost_usd": cost,
           "seconds": round(seconds, 1),
           "injected": {e: sum(len(x["additionalContext"]) for x in injected if x["hookEventName"] == e)
                        for e in events_of(arm)},
           "answer": answers[-1][:600]}
    if not passed:
        print(f"failed {name}: {answers[-1][:200]!r} {done.stderr[-300:]!r}", file=sys.stderr)
    shutil.rmtree(project, ignore_errors=True)
    return row


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repos", type=Path, required=True, help="directory holding the three clones")
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tasks", default="hook_ab_tasks.json", help="a file beside this one")
    parser.add_argument("--models", default="haiku")
    parser.add_argument("--arms", required=True, help="comma separated, see events_of")
    parser.add_argument("--conversations", action="store_true",
                        help="ask all of a project's questions in one conversation")
    parser.add_argument("--reps", type=int, default=1)
    parser.add_argument("--only", default="")
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--enable-live", action="store_true")
    args = parser.parse_args()
    if not args.enable_live:
        parser.error("starting model sessions needs --enable-live")
    args.arms = {name: Path(path).resolve(strict=True) if path else Path("/unused")
                 for name, _, path in (arm.partition("=") for arm in args.arms.split(","))}
    args.work = args.work.resolve()
    args.work.mkdir(parents=True, exist_ok=True)
    tasks = json.loads(Path(__file__).with_name(args.tasks).read_text(encoding="utf-8"))["tasks"]
    if args.conversations:
        asked = [t for t in tasks if t["kind"] != "fix"]
        tasks = [{"id": f"talk-{repo}", "repo": repo, "kind": "talk",
                  "prompts": [t["prompt"] for t in asked if t["repo"] == repo],
                  "expects": [t["expect"] for t in asked if t["repo"] == repo]}
                 for repo in dict.fromkeys(t["repo"] for t in asked)]
    runs = [(t, a, m, r) for t in tasks if args.only in t["id"] for a in args.arms
            for m in args.models.split(",") for r in range(args.reps)]
    random.Random(1).shuffle(runs)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool, args.out.open("a") as out:
        futures = [pool.submit(session, *run, args) for run in runs]
        for number, future in enumerate(concurrent.futures.as_completed(futures), 1):
            try:
                row = future.result()
            except Exception as error:  # one broken session must not lose the others
                print(f"session error: {error!r}", file=sys.stderr)
                continue
            out.write(json.dumps(row, ensure_ascii=False) + "\n")
            out.flush()
            print(f"{number}/{len(runs)} {row['task']} {row['arm']} {row['model']} passed={row['passed']} "
                  f"tools={row['tool_calls']} tokens={row['tokens']} cost={row['cost_usd']}")


if __name__ == "__main__":
    main()
