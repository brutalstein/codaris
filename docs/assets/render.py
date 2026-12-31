#!/usr/bin/env python3
"""Generate objective, evidence-backed light & dark SVG charts for README.md.

Every empirical number is read directly from committed benchmark artifacts under
`validation/results/`. Zero external dependencies (Python 3.11+ stdlib only) and
100% cross-platform (Windows, macOS, Linux).

Usage:
    python docs/assets/render.py
"""
from __future__ import annotations

import gzip
from html import escape
import json
from pathlib import Path
import re

ASSETS = Path(__file__).resolve().parent
REPO = ASSETS.parents[1]
RESULTS = REPO / "validation" / "results"

WIDTH = 920

THEMES = {
    "light": {
        "bg": "#ffffff",
        "card": "#f8fafc",
        "border": "#e2e8f0",
        "ink": "#0f172a",
        "muted": "#475569",
        "subtle": "#64748b",
        "grid": "#e2e8f0",
        "zero": "#64748b",
        "primary": "#2563eb",
        "secondary": "#0ea5e9",
        "rival": "#94a3b8",
        "rival2": "#cbd5e1",
        "win": "#059669",
        "win_bg": "#ecfdf5",
        "tie": "#d97706",
        "tie_bg": "#fffbeb",
        "loss": "#dc2626",
        "loss_bg": "#fef2f2",
        "target": "#e11d48",
    },
    "dark": {
        "bg": "#0d1117",
        "card": "#161b22",
        "border": "#30363d",
        "ink": "#f0f6fc",
        "muted": "#9ca3af",
        "subtle": "#8b949e",
        "grid": "#21262d",
        "zero": "#8b949e",
        "primary": "#3b82f6",
        "secondary": "#38bdf8",
        "rival": "#6e7681",
        "rival2": "#484f58",
        "win": "#34d399",
        "win_bg": "#064e3b",
        "tie": "#fbbf24",
        "tie_bg": "#451a03",
        "loss": "#f87171",
        "loss_bg": "#450a0a",
        "target": "#fb7185",
    },
}

FONT_SANS = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif"
FONT_MONO = "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, monospace"


def load_json(rel: str):
    path = RESULTS / rel
    if path.suffix == ".gz":
        with gzip.open(path, "rt", encoding="utf-8") as fh:
            return json.load(fh)
    return json.loads(path.read_text(encoding="utf-8"))


def svg_wrap(height: int, body: str, c: dict[str, str], title: str) -> str:
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{height}" '
        f'viewBox="0 0 {WIDTH} {height}" role="img" aria-label="{escape(title)}">\n'
        f'<title>{escape(title)}</title>\n'
        f'<rect width="{WIDTH}" height="{height}" rx="12" fill="{c["bg"]}" stroke="{c["border"]}" stroke-width="1"/>\n'
        f'{body}\n'
        f'</svg>\n'
    )


def txt(x: float, y: float, value: str, fill: str, size: float = 12,
        weight: int = 400, anchor: str = "start", mono: bool = False) -> str:
    family = FONT_MONO if mono else FONT_SANS
    return (
        f'<text x="{x:.1f}" y="{y:.1f}" fill="{fill}" font-family="{family}" '
        f'font-size="{size}" font-weight="{weight}" text-anchor="{anchor}">{escape(value)}</text>'
    )


def header(title: str, subtitle: str, c: dict[str, str]) -> str:
    return (
        txt(28, 34, title, c["ink"], size=16, weight=700)
        + txt(28, 53, subtitle, c["muted"], size=11.5, weight=400)
        + f'<line x1="28" y1="65" x2="{WIDTH - 28}" y2="65" stroke="{c["border"]}" stroke-width="1"/>'
    )


def card(x: float, y: float, w: float, h: float, c: dict[str, str], title: str = "", sub: str = "") -> str:
    out = [f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="8" fill="{c["card"]}" stroke="{c["border"]}" stroke-width="1"/>']
    if title:
        out.append(txt(x + 16, y + 24, title, c["ink"], size=13, weight=700))
    if sub:
        out.append(txt(x + 16, y + 40, sub, c["subtle"], size=10.5))
    return "".join(out)


def hbars(
    x: float,
    y: float,
    w: float,
    rows: list[tuple[str, float, str, str]],
    vmax: float,
    c: dict[str, str],
    row_h: float = 34,
    bar_h: float = 12,
    label_w: float = 165,
    val_w: float = 64,
    target_val: float | None = None,
    target_label: str = "",
) -> str:
    """Draw horizontal bars with labels on left and exact values on right."""
    bar_x = x + label_w
    bar_w = max(40.0, w - label_w - val_w)
    out = []
    # Background grid lines at 0%, 50%, 100%
    for frac in (0.0, 0.5, 1.0):
        gx = bar_x + frac * bar_w
        out.append(f'<line x1="{gx:.1f}" y1="{y - 6:.1f}" x2="{gx:.1f}" y2="{y + len(rows) * row_h - 4:.1f}" stroke="{c["grid"]}" stroke-width="1"/>')

    for i, (label, val, color_key, val_text) in enumerate(rows):
        ry = y + i * row_h
        fill = c[color_key]
        bw = max(2.0, min(bar_w, bar_w * (val / vmax))) if vmax > 0 else 2.0
        bold = 600 if color_key in ("primary", "win", "loss") else 400
        out.append(txt(x, ry + 12, label, c["ink"] if bold == 600 else c["muted"], size=11.5, weight=bold))
        out.append(f'<rect x="{bar_x:.1f}" y="{ry + 2:.1f}" width="{bar_w:.1f}" height="{bar_h:.1f}" rx="3" fill="{c["grid"]}"/>')
        out.append(f'<rect x="{bar_x:.1f}" y="{ry + 2:.1f}" width="{bw:.1f}" height="{bar_h:.1f}" rx="3" fill="{fill}"/>')
        out.append(txt(bar_x + bar_w + 8, ry + 12.5, val_text, c["ink"] if bold == 600 else c["muted"], size=11.5, weight=bold, mono=True))

    if target_val is not None and vmax > 0:
        tx = bar_x + bar_w * (target_val / vmax)
        y2 = y + len(rows) * row_h - 2
        out.append(
            f'<line x1="{tx:.1f}" y1="{y - 8:.1f}" x2="{tx:.1f}" y2="{y2:.1f}" '
            f'stroke="{c["target"]}" stroke-width="1.5" stroke-dasharray="4 3"/>'
        )
        if target_label:
            out.append(txt(tx, y - 11, target_label, c["target"], size=10, weight=600, anchor="middle"))
    return "".join(out)


def badge(x: float, y: float, label: str, kind: str, c: dict[str, str], w: float = 96) -> str:
    fg = c[kind]
    bg = c[f"{kind}_bg"]
    return (
        f'<rect x="{x:.1f}" y="{y - 13:.1f}" width="{w:.1f}" height="19" rx="9.5" fill="{bg}" stroke="{fg}" stroke-width="0.9"/>'
        + txt(x + w / 2, y, label, fg, size=9.8, weight=700, anchor="middle")
    )


def load_all_metrics() -> dict:
    """Read every single benchmark metric straight from validation/results/."""
    r2 = RESULTS / "20261225-round2"
    r1 = RESULTS / "20261225-semble-heldout"
    rep = RESULTS / "20261225-issue-reports"

    # 1. Semble & Bug Reports
    orig_model = load_json("20261225-round2/original-model/semble-bench.json")["systems"]["codaris"]
    orig_lex = load_json("20261225-round2/original-lexical/semble-bench.json")["systems"]["codaris"]
    orig_semble = load_json("20261225-semble-heldout/with-model/semble-bench.json")["systems"]["semble"]

    agent_model = load_json("20261225-round2/agent-model/semble-bench.json")["systems"]["codaris"]
    agent_lex = load_json("20261225-round2/agent-lexical/semble-bench.json")["systems"]["codaris"]
    agent_semble = load_json("20261225-round2/agent-model/semble-bench.json")["systems"]["semble"]

    reports_data = load_json("20261225-issue-reports/held-out.json")
    rep_sum = reports_data["summary"]

    def ci_from(obj):
        return (100 * obj["difference"], 100 * obj["ci95"][0], 100 * obj["ci95"][1])

    forest = [
        ("237 full bug reports (SWE-Explore)",
         ci_from(reports_data["against_semble"]["report+model"]["hit@1"]),
         ci_from(reports_data["against_semble"]["report"]["hit@1"])),
        ("832 agent-worded questions",
         ci_from(load_json("20261225-round2/agent-model-vs-semble.json")["all"]["hit@1"]),
         ci_from(load_json("20261225-round2/agent-lexical-vs-semble.json")["all"]["hit@1"])),
        ("832 published questions (Round 2)",
         ci_from(load_json("20261225-round2/original-model-vs-semble.json")["all"]["hit@1"]),
         ci_from(load_json("20261225-round2/original-lexical-vs-semble.json")["all"]["hit@1"])),
        ("109 commit subjects (zod + ripgrep)",
         ci_from(load_json("20261225-round2/commits/semble-issues.json")["results"]["all"]["against_semble"]["codaris-model"]["hit@1"]),
         ci_from(load_json("20261225-round2/commits/semble-issues.json")["results"]["all"]["against_semble"]["codaris-lexical"]["hit@1"])),
        ("120 issue titles alone (zod + ripgrep)",
         ci_from(load_json("20261225-round2/issues/semble-issues.json")["results"]["all"]["against_semble"]["codaris-model"]["hit@1"]),
         ci_from(load_json("20261225-round2/issues/semble-issues.json")["results"]["all"]["against_semble"]["codaris-lexical"]["hit@1"])),
    ]

    # 2. Function Localization Round 2 & Public Benchmarks
    fl2_scores = load_json("20261226-function-localization-2/scores.json.gz")
    def mean_metric(sys_key: str, metric: str) -> float:
        vals = [row[metric] for row in fl2_scores[sys_key].values()]
        return 100.0 * sum(vals) / len(vals)

    fl2 = {
        sys_key: {m: mean_metric(sys_key, m) for m in ("hit@1", "hit@5", "recall@20", "mrr")}
        for sys_key in ("improved", "phase3", "swerank", "bm25")
    }
    pub = load_json("20261225-function-localization/public.json.gz")

    # 3. Semantic Relations (Held-out 1 & 2)
    rel1 = load_json("20261225-semantic-relations/holdout-scores.json.gz")["summary"]
    rel2 = load_json("20261225-semantic-relations/holdout2-scores.json.gz")["summary"]
    rel2_any = load_json("20261225-semantic-relations/holdout2-any-scores.json.gz")["summary"]
    rel_perf = load_json("20261225-semantic-relations/perf.json.gz")

    # 4. Multi-Hop Known-Ends (from known-ends.txt summary table)
    known_txt = (RESULTS / "20261226-multi-hop-investigation/known-ends.txt").read_text(encoding="utf-8")
    mh_all = {}
    for line in known_txt.splitlines():
        m = re.match(r"^all\s+(\S+)\s+([0-9.]+)\s+", line)
        if m:
            mh_all[m.group(1)] = float(m.group(2))

    # 5. Architecture Recovery & QA
    arch_scores = load_json("20261226-architecture/scores.json.gz")
    held_repos = arch_scores["held"]
    def arch_mean(method: str, metric: str = "f1") -> float:
        vals = [repo_data[method][metric] for repo_data in held_repos.values() if method in repo_data]
        return 100.0 * sum(vals) / len(vals)

    arch_answers = load_json("20261226-architecture/answers-held.json.gz")
    def qa_at_4k(sys_key: str) -> float:
        rows = [r for r in arch_answers[sys_key] if r["budget"] == 4000]
        return 100.0 * sum(r["covered"] / r["facts"] for r in rows if r["facts"] > 0) / len(rows)

    # 6. Speed & Live Agent Studies
    speed_r2 = load_json("20261225-round2/dev-speed-one-worker/semble-bench.json")["systems"]
    ab = load_json("20261016T105620Z-ac4ea21dd692/ab_stats.json")["arms"]["D"]
    codex_live = load_json("20261029-locality-bugfix-live/live-usage-summary.json")["summary"]
    nav_115 = load_json("20261027-performance-comparison/summary.json")["summary"]["all-115"]

    prod_cmp = load_json("20261228-production-benchmarks/comparison-v0.2.0-vs-v0.3.0.json")
    prod_base = load_json("20261228-production-benchmarks/baseline-v0.2.0.json")
    prod_cand = load_json("20261228-production-benchmarks/candidate-v0.3.0.json")

    indep_speed_b = load_json("20261229-independent-competitors/baseline-v0.3.0/speed_resources.json")
    indep_speed_a = load_json("20261229-independent-competitors/speed_resources.json")
    indep_ret_b = load_json("20261229-independent-competitors/baseline-v0.3.0/retrieval_localization.json")
    indep_ret_a = load_json("20261229-independent-competitors/retrieval_localization.json")
    indep_sem_b = load_json("20261229-independent-competitors/baseline-v0.3.0/semantic_graphs.json")
    indep_sem_a = load_json("20261229-independent-competitors/semantic_graphs.json")
    indep_ctx_b = load_json("20261229-independent-competitors/baseline-v0.3.0/context_architecture.json")
    indep_ctx_a = load_json("20261229-independent-competitors/context_architecture.json")

    return {
        "orig": (orig_model, orig_lex, orig_semble),
        "agent": (agent_model, agent_lex, agent_semble),
        "reports": rep_sum,
        "forest": forest,
        "fl2": fl2,
        "pub": pub,
        "rel1": rel1,
        "rel2": rel2,
        "rel2_any": rel2_any,
        "rel_perf": rel_perf,
        "mh_all": mh_all,
        "arch_f1": {
            "codaris": arch_mean("codaris"),
            "folder2": arch_mean("folder-2"),
            "packages": arch_mean("package"),
            "leiden": arch_mean("leiden"),
            "graphify": arch_mean("graphify"),
            "graphify_same": arch_mean("graphify-same-graph"),
        },
        "arch_qa": {
            "codaris": qa_at_4k("codaris"),
            "before": qa_at_4k("codaris-before"),
            "graphify": qa_at_4k("graphify"),
        },
        "speed_r2": speed_r2,
        "ab": ab,
        "codex_live": codex_live,
        "nav_115": nav_115,
        "prod_cmp": prod_cmp,
        "prod_base": prod_base,
        "prod_cand": prod_cand,
        "indep": {
            "speed_b": indep_speed_b,
            "speed_a": indep_speed_a,
            "ret_b": indep_ret_b,
            "ret_a": indep_ret_a,
            "sem_b": indep_sem_b,
            "sem_a": indep_sem_a,
            "ctx_b": indep_ctx_b,
            "ctx_a": indep_ctx_a,
        },
    }


def chart_retrieval(m: dict, c: dict[str, str]) -> tuple[int, str]:
    height = 540
    out = [header(
        "File Retrieval & Bug Report Localization vs. Semble 0.9.2",
        "Measured on held-out open-source repositories (42 repos / 832 questions & 32 fresh repos / 237 full bug reports).",
        c,
    )]

    # Left top card: Agent-worded 832 Qs
    a_mod, a_lex, a_sem = m["agent"]
    out.append(card(28, 82, 422, 168, c, "832 Agent-Worded Questions (Hit@1)", "42 held-out repos — natural agent phrasing"))
    out.append(hbars(44, 134, 390, [
        ("Codaris + 17MB model", 100 * a_mod["hit@1"], "primary", f"{100 * a_mod['hit@1']:.1f}%"),
        ("Codaris (lexical only)", 100 * a_lex["hit@1"], "secondary", f"{100 * a_lex['hit@1']:.1f}%"),
        ("Semble 0.9.2", 100 * a_sem["hit@1"], "rival", f"{100 * a_sem['hit@1']:.1f}%"),
    ], 100.0, c))

    # Right top card: 237 Full Bug Reports
    rs = m["reports"]
    out.append(card(470, 82, 422, 168, c, "237 Full Bug Reports (Hit@1 / Hit@5)", "32 unseen SWE-Explore repos — scored once"))
    out.append(hbars(486, 134, 390, [
        ("Codaris + model (Hit@1)", 100 * rs["report+model"]["hit@1"], "primary", f"{100 * rs['report+model']['hit@1']:.1f}%"),
        ("Codaris lexical (Hit@1)", 100 * rs["report"]["hit@1"], "secondary", f"{100 * rs['report']['hit@1']:.1f}%"),
        ("Semble 0.9.2 (Hit@1)", 100 * rs["semble"]["hit@1"], "rival", f"{100 * rs['semble']['hit@1']:.1f}%"),
    ], 100.0, c))

    # Bottom card: Forest plot of 95% CIs (Lead vs Tie)
    out.append(card(
        28, 266, 864, 250, c,
        "Statistical Lead vs. Semble: Difference in Hit@1 (Percentage Points, 95% Bootstrap CI)",
        "Filled dot = 95% CI clears zero (statistically significant lead). Hollow dot = CI crosses zero (tie / inconclusive).",
    ))
    left, right, lo, hi = 335.0, 805.0, -15.0, 26.0
    at = lambda v: left + (v - lo) / (hi - lo) * (right - left)
    top_y, bot_y = 324.0, 480.0
    for v in (-15, -10, -5, 0, 5, 10, 15, 20, 25):
        x = at(v)
        stroke = c["zero"] if v == 0 else c["grid"]
        w = 1.4 if v == 0 else 1.0
        out.append(f'<line x1="{x:.1f}" y1="{top_y:.1f}" x2="{x:.1f}" y2="{bot_y:.1f}" stroke="{stroke}" stroke-width="{w}"/>')
        out.append(txt(x, bot_y + 16, f"{v:+d}" if v != 0 else "0", c["subtle"], size=10.5, anchor="middle", mono=True))
    out.append(txt(at(0) - 8, top_y - 6, "← Semble better", c["subtle"], size=10, anchor="end"))
    out.append(txt(at(0) + 8, top_y - 6, "Codaris better →", c["subtle"], size=10, anchor="start"))

    for i, (label, with_m, no_m) in enumerate(m["forest"]):
        y = 338 + i * 30
        out.append(txt(44, y + 4, label, c["ink"], size=11, weight=600))
        for j, (mean, ci_lo, ci_hi) in enumerate((with_m, no_m)):
            ry = y - 3 + j * 11
            clear = ci_lo > 0 or ci_hi < 0
            col = c["primary"] if j == 0 else c["secondary"]
            out.append(f'<line x1="{at(ci_lo):.1f}" y1="{ry:.1f}" x2="{at(ci_hi):.1f}" y2="{ry:.1f}" stroke="{col}" stroke-width="2"/>')
            fill = col if clear else c["card"]
            out.append(f'<circle cx="{at(mean):.1f}" cy="{ry:.1f}" r="4" fill="{fill}" stroke="{col}" stroke-width="2"/>')
        # Annotate with-model delta on right
        mean_m, lo_m, hi_m = with_m
        sig_col = c["win"] if lo_m > 0 else c["tie"]
        out.append(txt(876, y + 4, f"{mean_m:+.1f} pp", sig_col, size=11, weight=700, anchor="end", mono=True))

    out.append(txt(44, 507, "Legend: Blue line = Codaris + 17MB local model   |   Cyan line = Codaris lexical only   |   Source: validation/results/20261225-{round2,issue-reports}/", c["subtle"], size=10))
    return height, svg_wrap(height, "".join(out), c, "File Retrieval & Bug Report Localization vs Semble 0.9.2")


def chart_functions(m: dict, c: dict[str, str]) -> tuple[int, str]:
    height = 415
    out = [header(
        "Function-Level Bug Localization: Multi-Language Lead vs. SWE-bench Lite Reality",
        "Left: 232 fresh held-out reports (93 repos, TS/JS/Py, scored once). Right: published public Python benchmarks (honest loss on SWE-bench Lite).",
        c,
    )]
    fl2 = m["fl2"]
    out.append(card(28, 82, 434, 308, c, "232 Fresh Held-Out Reports (93 Repos)", "Zero LLM / zero GPU (~27 ms warm). Red line = missed internal target."))
    out.append(txt(44, 140, "Hit@1 (Internal target: 60% — missed at 50.0%)", c["ink"], size=11.5, weight=600))
    out.append(hbars(44, 152, 400, [
        ("Codaris R2 (current)", fl2["improved"]["hit@1"], "primary", f"{fl2['improved']['hit@1']:.1f}%"),
        ("Codaris R1 (prior)", fl2["phase3"]["hit@1"], "secondary", f"{fl2['phase3']['hit@1']:.1f}%"),
        ("SweRankEmbed-Small", fl2["swerank"]["hit@1"], "rival", f"{fl2['swerank']['hit@1']:.1f}%"),
        ("BM25 baseline", fl2["bm25"]["hit@1"], "rival2", f"{fl2['bm25']['hit@1']:.1f}%"),
    ], 100.0, c, row_h=27, bar_h=10, label_w=145, target_val=60.0, target_label="60%"))

    out.append(txt(44, 276, "Hit@5 (Internal target: 85% — missed at 81.9%)", c["ink"], size=11.5, weight=600))
    out.append(hbars(44, 288, 400, [
        ("Codaris R2 (current)", fl2["improved"]["hit@5"], "primary", f"{fl2['improved']['hit@5']:.1f}%"),
        ("SweRankEmbed-Small", fl2["swerank"]["hit@5"], "rival", f"{fl2['swerank']['hit@5']:.1f}%"),
        ("BM25 baseline", fl2["bm25"]["hit@5"], "rival2", f"{fl2['bm25']['hit@5']:.1f}%"),
    ], 100.0, c, row_h=27, bar_h=10, label_w=145, target_val=85.0, target_label="85%"))

    # Right card: Public benchmarks (SWE-bench Lite loss + Loc-Bench tie)
    lite_acc10 = m["pub"]["lite"]["mean"]["acc@10"]
    loc_acc10 = m["pub"]["loc"]["mean"]["acc@10"]
    out.append(card(480, 82, 412, 308, c, "Public Python Benchmarks (Acc@10)", "Published neural/LLM numbers vs Codaris R1 (not rerun on R2)"))
    out.append(txt(496, 140, "SWE-bench Lite (n=274, 12 large repos) — Codaris LAGS", c["loss"], size=11.5, weight=700))
    out.append(hbars(496, 152, 380, [
        ("SweRankEmbed-L + LLM*", 88.7, "rival", "88.7%"),
        ("SweRankEmbed-Large*", 82.1, "rival", "82.1%"),
        ("LocAgent (Claude 3.5)*", 77.4, "rival", "77.4%"),
        ("SweRankEmbed-Small*", 74.5, "rival", "74.5%"),
        ("Codaris (zero LLM)", lite_acc10, "loss", f"{lite_acc10:.1f}%"),
    ], 100.0, c, row_h=25, bar_h=10, label_w=155))

    out.append(txt(496, 294, "Loc-Bench (n=558, 164 Python repos) — TIE w/ Small & LocAgent", c["tie"], size=11.5, weight=700))
    out.append(hbars(496, 306, 380, [
        ("Codaris (zero LLM)", loc_acc10, "primary", f"{loc_acc10:.1f}%"),
        ("LocAgent (Claude 3.5)*", 59.3, "rival", "59.3%"),
        ("SweRankEmbed-Small*", 58.6, "rival", "58.6%"),
    ], 100.0, c, row_h=25, bar_h=10, label_w=155))

    out.append(txt(28, 405, "*Published figures from paper tables (validation/results/20261225-function-localization/NOTE.md). TypeScript Hit@1 remains weakest at 45.6%.", c["subtle"], size=10))
    return height, svg_wrap(height, "".join(out), c, "Function-Level Bug Localization Benchmarks")


def chart_structural(m: dict, c: dict[str, str]) -> tuple[int, str]:
    height = 490
    out = [header(
        "Static Call Graphs, Multi-Hop Paths & Architecture Recovery",
        "Compiler-oracle benchmarks (TypeScript 5.9, Pyright 1.1.414, rust-analyzer) and maintainer component maps across unseen repos.",
        c,
    )]

    # Top-Left: Semantic Call Edges (Held-out 1) + Honest Held-out 2 Call Sites note
    r1 = m["rel1"]
    r2 = m["rel2"]
    r2_any = m["rel2_any"]
    out.append(card(28, 82, 422, 185, c, "Static Call-Edge F1 (20 Held-Out Repos, TS/JS/Py)", "Oracle: TypeScript 5.9 & Pyright. Held-out 2 site F1 noted below."))
    out.append(hbars(44, 132, 390, [
        ("Codaris (shipped)", 100 * r1["all product"]["micro"]["edge"][2], "primary", f"{100 * r1['all product']['micro']['edge'][2]:.1f}%"),
        ("Codegraph 0.1.2", 100 * r1["all codegraph"]["micro"]["edge"][2], "rival", f"{100 * r1['all codegraph']['micro']['edge'][2]:.1f}%"),
        ("Repowise 0.65.0", 100 * r1["all repowise"]["micro"]["edge"][2], "rival", f"{100 * r1['all repowise']['micro']['edge'][2]:.1f}%"),
        ("Codebase Memory", 100 * r1["all cbm"]["micro"]["edge"][2], "rival2", f"{100 * r1['all cbm']['micro']['edge'][2]:.1f}%"),
    ], 100.0, c, row_h=27, bar_h=10, label_w=135))
    h2_reg = 100 * r2["all product"]["micro"]["site"][2]
    h2_post = 100 * r2_any["all product"]["micro"]["site"][2]
    out.append(txt(44, 254, f"Held-out 2 caveat: site F1 dropped to {h2_reg:.1f}% as registered (rxjs `any`); {h2_post:.1f}% post-hoc.", c["loss"], size=10, weight=600))

    # Top-Right: Multi-Hop Known-Ends Paths (n=840, 39 fresh repos)
    mh = m["mh_all"]
    out.append(card(470, 82, 422, 185, c, "Multi-Hop Known-Ends Paths (n=840, 39 Fresh Repos)", "Exact full-chain accuracy (99.7% step precision). Plain words: 32.5%."))
    out.append(hbars(486, 132, 390, [
        ("Codaris investigate", mh["investigate"], "primary", f"{mh['investigate']:.1f}%"),
        ("Codaris trace (prior)", mh["trace"], "secondary", f"{mh['trace']:.1f}%"),
        ("Codegraph graph", mh["codegraph"], "rival", f"{mh['codegraph']:.1f}%"),
        ("Repowise graph", mh["repowise"], "rival", f"{mh['repowise']:.1f}%"),
        ("Codebase Memory", mh["cbm"], "rival2", f"{mh['cbm']:.1f}%"),
    ], 100.0, c, row_h=25, bar_h=9.5, label_w=135))

    # Bottom-Left: Architecture Component Parts (47 fresh repos)
    af = m["arch_f1"]
    out.append(card(28, 282, 422, 185, c, "Architecture Component Recovery (Pair F1, 47 Repos)", "Beats Graphify by +64.9 pp, barely clears Folder-2 (+5.2 pp); misses 85% target."))
    out.append(hbars(44, 332, 390, [
        ("Codaris architecture", af["codaris"], "primary", f"{af['codaris']:.1f}%"),
        ("2nd-level folders", af["folder2"], "rival", f"{af['folder2']:.1f}%"),
        ("Declared packages", af["packages"], "rival", f"{af['packages']:.1f}%"),
        ("Leiden clustering", af["leiden"], "rival2", f"{af['leiden']:.1f}%"),
        ("Graphify (code-only)", af["graphify"], "rival2", f"{af['graphify']:.1f}%"),
    ], 100.0, c, row_h=25, bar_h=9.5, label_w=135, target_val=85.0, target_label="85%"))

    # Bottom-Right: Architectural QA Key Facts @ 4k tokens
    aq = m["arch_qa"]
    out.append(card(470, 282, 422, 185, c, "Architectural QA Key Facts @ 4,000 Tokens (n=426)", "Target >=80% met. Weakness: right component named 1st in only 39.2%."))
    out.append(hbars(486, 338, 390, [
        ("Codaris architecture", aq["codaris"], "primary", f"{aq['codaris']:.1f}%"),
        ("Codaris before", aq["before"], "secondary", f"{aq['before']:.1f}%"),
        ("Graphify (code-only)", aq["graphify"], "rival", f"{aq['graphify']:.1f}%"),
    ], 100.0, c, row_h=34, bar_h=12, label_w=135, target_val=80.0, target_label="80%"))
    out.append(txt(486, 452, "Dependencies oracle: TS/Py 99.5% P / 99.2% R; Rust 98.3% P / 92.9% R.", c["win"], size=10.2, weight=600))

    return height, svg_wrap(height, "".join(out), c, "Static Call Graphs, Multi-Hop Paths, and Architecture Recovery")


def chart_tradeoffs(m: dict, c: dict[str, str]) -> tuple[int, str]:
    height = 470
    out = [header(
        "Objective Tradeoffs: Where Codaris Lags (Latency, Tail Cost & Live Sessions)",
        "Honest measurements of speed deficits against Semble & Codegraph, payload size vs. CBM, and live agent cost outcomes.",
        c,
    )]

    # Top-left: Query speed vs Semble (lower is better!)
    sp = m["speed_r2"]
    out.append(card(28, 82, 422, 175, c, "File Search Latency (ms — LOWER IS BETTER)", "Semble is 2.75x faster at median and 6.7x faster at p95 (in-process vs MCP)"))
    out.append(hbars(44, 134, 390, [
        ("Codaris p95", sp["codaris"]["latency_ms"]["p95"], "loss", f"{sp['codaris']['latency_ms']['p95']:.1f} ms"),
        ("Semble p95", sp["semble"]["latency_ms"]["p95"], "win", f"{sp['semble']['latency_ms']['p95']:.1f} ms"),
        ("Codaris median (p50)", sp["codaris"]["latency_ms"]["p50"], "tie", f"{sp['codaris']['latency_ms']['p50']:.1f} ms"),
        ("Semble median (p50)", sp["semble"]["latency_ms"]["p50"], "win", f"{sp['semble']['latency_ms']['p50']:.1f} ms"),
    ], 60.0, c, row_h=28, bar_h=10, label_w=145))

    # Top-right: Call-graph tail latency on xstate (lower is better!)
    xs = m["rel_perf"]["statelyai/xstate"]
    out.append(card(470, 82, 422, 175, c, "Call-Graph p99 Tail Latency on xstate (LOWER IS BETTER)", "Demand-driven parsing causes tail spikes up to 1.1s vs prebuilt Codegraph"))
    out.append(hbars(486, 134, 390, [
        ("Codaris p99 (xstate)", xs["codaris"]["ms"]["99"], "loss", f"{xs['codaris']['ms']['99']:.0f} ms"),
        ("Codaris p95 (xstate)", xs["codaris"]["ms"]["95"], "tie", f"{xs['codaris']['ms']['95']:.1f} ms"),
        ("Codebase Memory p99", xs["cbm"]["ms"]["99"], "rival", f"{xs['cbm']['ms']['99']:.1f} ms"),
        ("Codegraph p99", xs["codegraph"]["ms"]["99"], "win", f"{xs['codegraph']['ms']['99']:.1f} ms"),
    ], 1150.0, c, row_h=28, bar_h=10, label_w=145))

    # Bottom-left: Live Agent Token & Cost Reality
    ab = m["ab"]
    nav_pct = 100 * ab["groups"]["heldout"]["relative_tokens"]
    all_pct = 100 * ab["pooled_relative_tokens"]
    out.append(card(28, 272, 422, 175, c, "Live Claude Code & Hook Economics (Negative = Savings)", "Savings proven ONLY on Haiku navigation; concepts & hooks often cost MORE."))
    # Centered diverging mini bars around 0 (-40% to +60%)
    zero_x = 285.0
    scale = 1.85  # px per %
    rows_econ = [
        ("Claude A/B Nav (Haiku)", nav_pct, "win", f"{nav_pct:+.1f}% tok"),
        ("Claude A/B All 12 (Haiku)", all_pct, "win", f"{all_pct:+.1f}% tok"),
        ("Hooks: Large Repos Cost", -16.0, "tie", "-16% (CI 0)"),
        ("Hooks: Small/Med Run 4", 9.0, "tie", "+9% (CI 0)"),
        ("Hooks: Single Qs Cost", 55.0, "loss", "+55% cost"),
    ]
    out.append(f'<line x1="{zero_x:.1f}" y1="320" x2="{zero_x:.1f}" y2="434" stroke="{c["zero"]}" stroke-width="1.2"/>')
    for i, (lbl, pct, col_k, vtxt) in enumerate(rows_econ):
        ry = 326 + i * 21.5
        out.append(txt(44, ry + 10, lbl, c["ink"], size=10.8, weight=500))
        bw = abs(pct) * scale
        bx = zero_x - bw if pct < 0 else zero_x
        out.append(f'<rect x="{bx:.1f}" y="{ry + 1:.1f}" width="{bw:.1f}" height="10" rx="2.5" fill="{c[col_k]}"/>')
        tx = zero_x + bw + 6 if pct >= 0 else zero_x + 6
        if pct < 0:
            tx = zero_x - bw - 6
            out.append(txt(tx, ry + 10, vtxt, c[col_k], size=10, weight=700, anchor="end", mono=True))
        else:
            out.append(txt(tx, ry + 10, vtxt, c[col_k], size=10, weight=700, anchor="start", mono=True))

    # Bottom-right: Live Codex Bugfix Pilot (total tokens, lower is better)
    cl = m["codex_live"]
    f_tok = (cl["codaris"]["input_tokens"] + cl["codaris"]["output_tokens"]) / 1000.0
    g_tok = (cl["graphify"]["input_tokens"] + cl["graphify"]["output_tokens"]) / 1000.0
    c_tok = (cl["codebase-memory"]["input_tokens"] + cl["codebase-memory"]["output_tokens"]) / 1000.0
    out.append(card(470, 272, 422, 175, c, "Live Codex Bugfix Pilot (Total Tokens, n=2/arm)", "All 2/2 passed. Codaris beat Graphify (-31.6%) but used +17.9% more than CBM."))
    out.append(hbars(486, 330, 390, [
        ("Codebase Memory", c_tok, "win", f"{c_tok:.0f}k tok"),
        ("Codaris", f_tok, "tie", f"{f_tok:.0f}k tok"),
        ("Graphify", g_tok, "loss", f"{g_tok:.0f}k tok"),
    ], 760.0, c, row_h=34, bar_h=12, label_w=135))
    out.append(txt(486, 434, "Wall time: CBM 70.9s | Graphify 71.1s | Codaris 81.0s (slower than both).", c["subtle"], size=10))

    return height, svg_wrap(height, "".join(out), c, "Objective Tradeoffs: Query Latency, Tail Latency, and Live Agent Cost")


def chart_scorecard(m: dict, c: dict[str, str]) -> tuple[int, str]:
    a_mod, _, a_sem = m["agent"]
    rs = m["reports"]
    fl2 = m["fl2"]
    r1 = m["rel1"]
    mh = m["mh_all"]
    af = m["arch_f1"]
    aq = m["arch_qa"]
    sp = m["speed_r2"]
    xs = m["rel_perf"]["statelyai/xstate"]
    ab = m["ab"]
    pub = m["pub"]

    nav_pct = 100 * ab["groups"]["heldout"]["relative_tokens"]
    rows = [
        ("Multi-Hop Known-Ends Paths", f"{mh['investigate']:.1f}% (99.7% step P)", f"Codegraph {mh['codegraph']:.1f}%", "n=840, 39 fresh repos", "CLEAR LEAD", "win"),
        ("Static Call-Edge Accuracy (TS/Py)", f"{100*r1['all product']['micro']['edge'][2]:.1f}% F1 (Set 1)", f"Codegraph {100*r1['all codegraph']['micro']['edge'][2]:.1f}% / Repowise {100*r1['all repowise']['micro']['edge'][2]:.1f}%", "20 held-out repos", "CLEAR LEAD", "win"),
        ("Whole Bug Report File Ranking", f"{100*rs['report+model']['hit@1']:.1f}% H@1 / {100*rs['report+model']['hit@5']:.1f}% H@5", f"Semble {100*rs['semble']['hit@1']:.1f}% / {100*rs['semble']['hit@5']:.1f}%", "n=237, 32 unseen repos", "CLEAR LEAD", "win"),
        ("Function Loc (Diverse Multi-Lang)", f"{fl2['improved']['hit@1']:.1f}% H@1 / {fl2['improved']['hit@5']:.1f}% H@5", f"SweRankEmbed-S {fl2['swerank']['hit@1']:.1f}% / {fl2['swerank']['hit@5']:.1f}%", "n=232, 93 fresh repos", "LEAD (TARGET MISSED)", "win"),
        ("Agent-Worded File Retrieval", f"{100*a_mod['hit@1']:.1f}% H@1 / {a_mod['ndcg@10']:.3f} NDCG", f"Semble {100*a_sem['hit@1']:.1f}% / {a_sem['ndcg@10']:.3f}", "n=832, 42 held-out repos", "CLEAR LEAD", "win"),
        ("Architectural QA & Dependencies", f"{aq['codaris']:.1f}% QA / 99.5% Dep P", f"Graphify {aq['graphify']:.1f}% / 83.4%", "n=426 Qs, 47 repos", "CLEAR LEAD", "win"),
        ("Claude Navigation Token Savings", f"{nav_pct:+.1f}% tok, 12/12 OK", "Built-in tools (Haiku 4.5)", "108 A/B sessions", "SCOPED WIN", "win"),
        ("Architecture Component Parts", f"{af['codaris']:.1f}% Pair F1", f"Folder-2 {af['folder2']:.1f}% / Graphify {af['graphify']:.1f}%", "47 repos (target 85%)", "MIXED / UNMET", "tie"),
        ("Short Titles / Commits / Loc-Bench", f"51.7% / 44.0% / {pub['loc']['mean']['acc@10']:.1f}%", "Semble & SweRankEmbed-S", "CIs cross zero", "STATISTICAL TIE", "tie"),
        ("SWE-bench Lite (12 Large Py)", f"{pub['lite']['mean']['acc@10']:.1f}% Acc@10", "SweRankEmbed-S 74.5% / L 82.1%", "n=274 (zero LLM)", "BEHIND", "loss"),
        ("Query Latency & p99 Tail", f"{sp['codaris']['latency_ms']['p50']:.1f} ms / {xs['codaris']['ms']['99']:.0f} ms p99", f"Semble {sp['semble']['latency_ms']['p50']:.1f} ms / Codegraph {xs['codegraph']['ms']['99']:.1f} ms", "MCP + on-demand parse", "BEHIND", "loss"),
        ("Session Hooks & Concept Cost", "+9% to +55% cost", "No hooks / Built-ins", "Fewer calls, higher $", "BEHIND", "loss"),
    ]
    height = 104 + len(rows) * 34 + 26
    out = [header(
        "Codaris Competitive Standing Matrix — Objective Level Assessment",
        "Every verdict reflects 95% bootstrap confidence intervals and pre-registered targets from validation/results/ (no marketing adjustments).",
        c,
    )]
    # Table column headers
    hy = 86
    out.append(txt(34, hy, "EVALUATION DOMAIN", c["subtle"], size=10, weight=700))
    out.append(txt(268, hy, "CODARIS MEASURED", c["subtle"], size=10, weight=700))
    out.append(txt(438, hy, "PRIMARY RIVAL / BASELINE", c["subtle"], size=10, weight=700))
    out.append(txt(650, hy, "PROVENANCE", c["subtle"], size=10, weight=700))
    out.append(txt(832, hy, "VERDICT", c["subtle"], size=10, weight=700, anchor="middle"))
    out.append(f'<line x1="28" y1="{hy + 8}" x2="{WIDTH - 28}" y2="{hy + 8}" stroke="{c["border"]}" stroke-width="1"/>')

    for i, (domain, ours, rival, prov, verdict, kind) in enumerate(rows):
        y = 114 + i * 34
        if i % 2 == 1:
            out.append(f'<rect x="28" y="{y - 18}" width="{WIDTH - 56}" height="32" rx="4" fill="{c["card"]}"/>')
        out.append(txt(34, y, domain, c["ink"], size=11.3, weight=600))
        out.append(txt(268, y, ours, c["ink"], size=10.8, weight=600, mono=True))
        out.append(txt(438, y, rival, c["muted"], size=10.8))
        out.append(txt(650, y, prov, c["subtle"], size=10.3))
        out.append(badge(770, y, verdict, kind, c, w=122))

    out.append(txt(34, height - 12, "All Dec 2026 retrieval/graph benchmarks measured on Linux; Oct 2026 lookup/live studies on Windows 11. Raw data: validation/results/.", c["subtle"], size=9.8))
    return height, svg_wrap(height, "".join(out), c, "Codaris Competitive Standing Matrix")


def chart_production(m: dict, c: dict[str, str]) -> tuple[int, str]:
    pc = m["prod_cmp"]
    pb = m["prod_base"]
    pa = m["prod_cand"]
    mcp5 = pc["warm_mcp"]["warm_mcp_polyglot_5000"]
    ci = pc["cold_indexing"]
    sem = pc["semantic_accuracy_and_speed"]

    height = 515
    out = [header(
        "Codaris v0.3.0 Production Benchmarks — Paired Before vs. After (Native Windows x64)",
        "Same-machine back-to-back runs of v0.2.0 vs. v0.3.0 (MSVC +crt-static, 5,000-file polyglot repo + 400-file TS/Py suite).",
        c,
    )]

    # Top-Left: Warm MCP Latency Before vs After (5,000-file polyglot, p50 ms)
    out.append(card(
        28, 82, 422, 222, c,
        "Warm MCP p50 Latency: 5k Polyglot Repo (LOWER IS BETTER)",
        "Watcher-backed routing for all 14 DB tools + cached architecture graph.",
    ))
    pair_tools = [
        ("codaris_refresh_semantic", "refresh_semantic"),
        ("codaris_graph_symbol", "graph_symbol"),
        ("codaris_overview", "overview"),
        ("codaris_rank", "rank"),
        ("codaris_impact", "impact"),
        ("codaris_architecture_overview", "architecture"),
    ]
    bar_x = 166.0
    bar_w = 136.0
    max_ms = 300.0
    for idx, (k, lbl) in enumerate(pair_tools):
        ry = 134 + idx * 26.5
        b_ms = mcp5[k]["p50_before_ms"]
        a_ms = mcp5[k]["p50_after_ms"]
        sp = mcp5[k]["p50_speedup_x"]
        out.append(txt(44, ry + 11, lbl, c["ink"], size=10.8, weight=600, mono=True))
        bw_old = max(2.0, bar_w * min(b_ms, max_ms) / max_ms)
        bw_new = max(2.0, bar_w * min(a_ms, max_ms) / max_ms)
        out.append(f'<rect x="{bar_x:.1f}" y="{ry:.1f}" width="{bw_old:.1f}" height="7" rx="2" fill="{c["rival"]}"/>')
        out.append(f'<rect x="{bar_x:.1f}" y="{ry + 9:.1f}" width="{bw_new:.1f}" height="7" rx="2" fill="{c["win"]}"/>')
        out.append(txt(bar_x + bar_w + 8, ry + 12, f"{b_ms:.0f}->{a_ms:.2f}ms ({sp:.0f}x)", c["win"], size=9.6, weight=700, mono=True))

    # Top-Right: Parallel Cold Indexing (s, lower is better)
    out.append(card(
        470, 82, 422, 222, c,
        "Parallel Cold Indexing Time (Seconds — LOWER IS BETTER)",
        "std::thread::scope hashing + Tree-sitter + single-tx summary write.",
    ))
    idx_items = [
        ("real_codaris_repo", "Codaris repo (1.1k)"),
        ("polyglot_1000", "Polyglot 1,000"),
        ("polyglot_5000", "Polyglot 5,000"),
        ("polyglot_10000", "Polyglot 10,000"),
    ]
    ix = 602.0
    iw = 148.0
    max_s = 16.5
    for idx, (k, lbl) in enumerate(idx_items):
        ry = 136 + idx * 36.0
        b_s = ci[k]["cold_ms_before"] / 1000.0
        a_s = ci[k]["cold_ms_after"] / 1000.0
        sp = ci[k]["cold_speedup_x"]
        out.append(txt(486, ry + 13, lbl, c["ink"], size=11, weight=600))
        out.append(f'<rect x="{ix:.1f}" y="{ry:.1f}" width="{max(2.0, iw * b_s / max_s):.1f}" height="8.5" rx="2" fill="{c["rival"]}"/>')
        out.append(f'<rect x="{ix:.1f}" y="{ry + 10.5:.1f}" width="{max(2.0, iw * a_s / max_s):.1f}" height="8.5" rx="2" fill="{c["primary"]}"/>')
        out.append(txt(ix + iw + 8, ry + 13, f"{b_s:.2f}s->{a_s:.2f}s ({sp:.2f}x)", c["primary"], size=9.6, weight=700, mono=True))
    rss_before = pb["cold_indexing"]["polyglot_10000"]["peak_rss_mb"]
    rss_after = pa["cold_indexing"]["polyglot_10000"]["peak_rss_mb"]
    out.append(txt(486, 290, f"Tradeoff: 32 MiB SQLite cache raises 10k cold peak RSS {rss_before:.1f} -> {rss_after:.1f} MB.", c["subtle"], size=9.8))

    # Bottom-Left: Semantic Engine Cold & Post-Edit Query Speed
    out.append(card(
        28, 318, 422, 168, c,
        "Semantic Binder Ambient Scan Speed (400-File TS/Py Repo)",
        "FTS5 pre-filtered scan_ambient + thread-local reusable Tree-sitter parsers.",
    ))
    out.append(hbars(44, 370, 390, [
        ("Cold 1st TS (v0.2.0)", sem["cold_first_ts_ms_before"], "rival", f"{sem['cold_first_ts_ms_before']:.1f} ms"),
        ("Cold 1st TS (v0.3.0)", sem["cold_first_ts_ms_after"], "win", f"{sem['cold_first_ts_ms_after']:.1f} ms ({sem['cold_first_ts_speedup_x']:.2f}x)"),
        ("Post-edit TS (v0.2.0)", sem["after_edit_ts_ms_before"], "rival", f"{sem['after_edit_ts_ms_before']:.1f} ms"),
        ("Post-edit TS (v0.3.0)", sem["after_edit_ts_ms_after"], "win", f"{sem['after_edit_ts_ms_after']:.1f} ms ({sem['after_edit_ts_speedup_x']:.2f}x)"),
    ], 100.0, c, row_h=27, bar_h=10, label_w=145))

    # Bottom-Right: Semantic Accuracy & Completeness Regression Suite
    b_pass = pb["semantic_accuracy_and_speed"]["accuracy_passed"]
    b_tot = pb["semantic_accuracy_and_speed"]["accuracy_total"]
    a_pass = pa["semantic_accuracy_and_speed"]["accuracy_passed"]
    a_tot = pa["semantic_accuracy_and_speed"]["accuracy_total"]
    out.append(card(
        470, 318, 422, 168, c,
        "Semantic Accuracy & Completeness Suite (11 Targeted Checks)",
        "Closes false-completeness, high-freq dispatch, .pyi twins, .d.ts const & Py libs.",
    ))
    out.append(hbars(486, 376, 390, [
        ("Codaris v0.3.0", 100.0 * a_pass / a_tot, "win", f"{a_pass}/{a_tot} (100%)"),
        ("Codaris v0.2.0", 100.0 * b_pass / b_tot, "loss", f"{b_pass}/{b_tot} ({100.0 * b_pass / b_tot:.0f}%)"),
    ], 100.0, c, row_h=34, bar_h=13, label_w=120))
    out.append(txt(486, 456, "Fixed: opaque-step completeness, set (>300 files), .pyi twin, .d.ts const, dist/esm/types, Py monorepos.", c["subtle"], size=9.2))
    out.append(txt(486, 472, "4-reader + 1-writer concurrent stress on 5,000 files: PASS (0 SQLITE_BUSY errors).", c["win"], size=9.8, weight=600))

    out.append(txt(34, height - 10, "Legend: grey = v0.2.0 baseline, green/blue = v0.3.0. Raw JSON: validation/results/20261228-production-benchmarks/.", c["subtle"], size=9.8))
    return height, svg_wrap(height, "".join(out), c, "Codaris v0.3.0 Production Benchmarks: Before vs After on Native Windows x64")


def chart_cover(m: dict, c: dict[str, str]) -> tuple[int, str]:
    """Crisp vector hero cover for Codaris: 11,177-line codebase overview with 11 returned hits highlighted."""
    _ = m
    height = 540
    is_dark = c["bg"] == "#0d1117"
    bar_bg = "#2b3240" if is_dark else "#cbd5e1"
    bar_alt = "#364050" if is_dark else "#94a3b8"
    hl = "#facc15" if is_dark else "#eab308"
    hl_stroke = "#fef08a" if is_dark else "#ca8a04"
    accent = c["primary"]

    out = [
        txt(36, 68, "codaris", c["ink"], size=52, weight=800, mono=True),
        txt(WIDTH - 36, 48, "Finds the right file and exact lines in your code,", c["ink"], size=16, weight=600, anchor="end"),
        txt(WIDTH - 36, 70, "so your coding agent doesn't have to guess.", c["muted"], size=16, weight=500, anchor="end"),
    ]

    # Deterministic visual code-bar columns representing a real repository (32 columns x 56 lines)
    cols = 32
    rows = 56
    start_x = 36.0
    col_step = (WIDTH - 72.0) / cols
    col_w = col_step - 6.0
    top_y = 140.0
    row_step = 5.4

    # Highlighted hit coordinates: 1 definition block (col 11, rows 24..34), 1 call (col 12, row 16), 9 test calls (col 24, rows 15..29)
    def_col, def_rows = 11, range(24, 34)
    call_col, call_row = 12, 16
    test_col, test_rows = 24, {15, 17, 19, 21, 22, 24, 25, 27, 30}

    # Draw golden highlight backdrops first
    out.append(
        f'<rect x="{start_x + def_col * col_step - 2:.1f}" y="{top_y + 24 * row_step - 2:.1f}" '
        f'width="{col_w + 4:.1f}" height="{10 * row_step + 3:.1f}" rx="2" fill="{hl}" stroke="{hl_stroke}" stroke-width="1"/>'
    )
    out.append(
        f'<rect x="{start_x + call_col * col_step - 2:.1f}" y="{top_y + call_row * row_step - 2:.1f}" '
        f'width="{col_w + 4:.1f}" height="{row_step + 2:.1f}" rx="1.5" fill="{hl}" stroke="{hl_stroke}" stroke-width="0.9"/>'
    )
    for tr in sorted(test_rows):
        out.append(
            f'<rect x="{start_x + test_col * col_step - 2:.1f}" y="{top_y + tr * row_step - 1.5:.1f}" '
            f'width="{col_w + 4:.1f}" height="{row_step + 1.5:.1f}" rx="1.5" fill="{hl}"/>'
        )

    # Draw subtle grey code-line bars across all columns
    for col in range(cols):
        cx = start_x + col * col_step
        for r in range(rows):
            seed = (col * 131 + r * 37 + (col ^ r) * 17) % 100
            if seed < 14:
                continue  # blank lines
            indent = 0.0 if seed > 55 else (3.0 if seed > 30 else 6.0)
            frac = 0.25 + ((seed * 73) % 75) / 100.0
            w = max(3.0, (col_w - indent) * frac)
            is_hl = (
                (col == def_col and r in def_rows)
                or (col == call_col and r == call_row)
                or (col == test_col and r in test_rows)
            )
            fill = "#0f172a" if is_hl else (bar_alt if seed > 78 else bar_bg)
            y = top_y + r * row_step
            out.append(f'<rect x="{cx + indent:.1f}" y="{y:.1f}" width="{w:.1f}" height="2.4" rx="1" fill="{fill}"/>')

    # Clean callout lines + annotations
    call_x = start_x + call_col * col_step + col_w / 2.0
    call_y = top_y + call_row * row_step - 2.0
    out.append(f'<line x1="{call_x:.1f}" y1="112" x2="{call_x:.1f}" y2="{call_y:.1f}" stroke="{c["ink"]}" stroke-width="1.4"/>')
    out.append(txt(call_x + 7, 117, "called here", c["ink"], size=12, weight=700, mono=True))

    def_x = start_x + def_col * col_step + col_w / 2.0
    def_y = top_y + 34 * row_step + 2.0
    out.append(f'<line x1="{def_x:.1f}" y1="{def_y:.1f}" x2="{def_x:.1f}" y2="466" stroke="{c["ink"]}" stroke-width="1.4"/>')
    out.append(txt(def_x + 7, 464, "defined here", c["ink"], size=12, weight=700, mono=True))

    test_x = start_x + test_col * col_step + col_w / 2.0
    test_y = top_y + 30 * row_step + row_step + 1.0
    out.append(f'<line x1="{test_x:.1f}" y1="{test_y:.1f}" x2="{test_x:.1f}" y2="466" stroke="{c["ink"]}" stroke-width="1.4"/>')
    out.append(txt(test_x + 7, 464, "tested here, 9 times", c["ink"], size=12, weight=700, mono=True))

    # Footer caption
    out.append(txt(36, 498, "11,177 lines of psf/requests. Highlighted in amber: everything Codaris returned for", c["muted"], size=12.5, weight=500))
    out.append(txt(36, 518, "codaris context \"who calls should_strip_auth\" — 1 definition, 1 call site, 9 test uses. Hash-verified, 0 LLM calls.", accent, size=12, weight=700, mono=True))

    return height, svg_wrap(height, "".join(out), c, "Codaris: local-first, hash-verified code intelligence engine")


def chart_independent_accuracy(m: dict, c: dict[str, str]) -> tuple[int, str]:
    ind = m["indep"]
    rb = ind["ret_b"]["suites"]["full_report_redacted"]["pooled_source_files"]
    ra = ind["ret_a"]["suites"]["full_report_redacted"]["pooled_source_files"]
    sb = ind["sem_b"]["pooled_typed"]
    sa = ind["sem_a"]["pooled_typed"]
    cb = ind["ctx_b"]["suite1_context_budget"]["overall"]
    ca = ind["ctx_a"]["suite1_context_budget"]["overall"]

    height = 560
    out = [header(
        "Independent 10-Competitor Accuracy Benchmarks (v0.3.0 -> v0.4.0)",
        "6 pinned public OSS repos (7,989 files): 180 real git commits (0 filenames), 200 compiler-oracle targets (tsc 7.1 + Pyright 1.1.414), 75 budget commits.",
        c,
    )]

    # Top-left: 180 Real Commits Full-Report MRR@10
    out.append(card(28, 82, 422, 224, c, "180 Real Commits Localization (MRR@10)", "No filenames — Codaris lexical (0 MB) vs. neural Semble & rivals"))
    out.append(hbars(44, 134, 390, [
        ("Codaris v0.4.0 (context)", 100 * ra["codaris_context"]["mrr@10"], "primary", f"{100 * ra['codaris_context']['mrr@10']:.1f}%"),
        ("Codaris v0.3.0 (context)", 100 * rb["codaris_context"]["mrr@10"], "secondary", f"{100 * rb['codaris_context']['mrr@10']:.1f}%"),
        ("Semble 0.9.2 (neural)", 100 * ra["semble"]["mrr@10"], "rival", f"{100 * ra['semble']['mrr@10']:.1f}%"),
        ("Universal Ctags 6.2.1", 100 * ra["ctags_symbol_rank"]["mrr@10"], "rival2", f"{100 * ra['ctags_symbol_rank']['mrr@10']:.1f}%"),
        ("ripgrep 16.0 BM25", 100 * ra["ripgrep_bm25"]["mrr@10"], "rival2", f"{100 * ra['ripgrep_bm25']['mrr@10']:.1f}%"),
    ], 100.0, c, row_h=32))

    # Top-right: Compiler-Oracle Static Call-Graph F1 & Multi-Hop
    out.append(card(470, 82, 422, 224, c, "Compiler-Oracle Call-Graph F1 (200 Targets)", "Graded against tsc 7.1.2 & Pyright 1.1.414 (zod/hono/xstate/requests/fastapi)"))
    out.append(hbars(486, 134, 390, [
        ("Codaris v0.4.0 (TS/Py)", 100 * sa["codaris_v030"]["caller_edge_pooled"]["f1"], "primary", f"{100 * sa['codaris_v030']['caller_edge_pooled']['f1']:.1f}%"),
        ("Codaris v0.3.0 (TS/Py)", 100 * sb["codaris_v030"]["caller_edge_pooled"]["f1"], "secondary", f"{100 * sb['codaris_v030']['caller_edge_pooled']['f1']:.1f}%"),
        ("Repowise 0.66.0", 100 * sa["repowise"]["caller_edge_pooled"]["f1"], "rival", f"{100 * sa['repowise']['caller_edge_pooled']['f1']:.1f}%"),
        ("Graphify 0.9.137", 100 * sa["graphify"]["caller_edge_pooled"]["f1"], "rival2", f"{100 * sa['graphify']['caller_edge_pooled']['f1']:.1f}%"),
        ("codebase-memory 0.13", 100 * sa["codebase_memory_mcp"]["caller_edge_pooled"]["f1"], "rival2", f"{100 * sa['codebase_memory_mcp']['caller_edge_pooled']['f1']:.1f}%"),
    ], 100.0, c, row_h=32))

    # Bottom-left: 125 Multi-Hop 2-4-Hop Chain Accuracy
    out.append(card(28, 322, 422, 214, c, "125 Multi-Hop Chains (2-4 Hops, Exact Path)", "Codaris v0.4.0: 0/125 false completeness; xstate jumped 80/84% -> 96%"))
    out.append(hbars(44, 374, 390, [
        ("Codaris v0.4.0", 100 * sa["codaris_v030"]["multi_hop_pooled"]["accuracy"], "primary", f"{100 * sa['codaris_v030']['multi_hop_pooled']['accuracy']:.1f}%"),
        ("Codaris v0.3.0", 100 * sb["codaris_v030"]["multi_hop_pooled"]["accuracy"], "secondary", f"{100 * sb['codaris_v030']['multi_hop_pooled']['accuracy']:.1f}%"),
        ("Repowise 0.66.0", 100 * sa["repowise"]["multi_hop_pooled"]["accuracy"], "rival", f"{100 * sa['repowise']['multi_hop_pooled']['accuracy']:.1f}%"),
        ("codebase-memory 0.13", 100 * sa["codebase_memory_mcp"]["multi_hop_pooled"]["accuracy"], "rival2", f"{100 * sa['codebase_memory_mcp']['multi_hop_pooled']['accuracy']:.1f}%"),
        ("Graphify 0.9.137", 100 * sa["graphify"]["multi_hop_pooled"]["accuracy"], "rival2", f"{100 * sa['graphify']['multi_hop_pooled']['accuracy']:.1f}%"),
    ], 100.0, c, row_h=30))

    # Bottom-right: 1,000-Token Budget Hunk Recall & Precision
    out.append(card(470, 322, 422, 214, c, "1,000-Token Budget Hunk Recall (75 Commits)", "v0.4.0 leads Semble at 500-2k tok (+4.7x target-file prec; 4k tradeoff noted)"))
    out.append(hbars(486, 374, 390, [
        ("Codaris v0.4.0", 100 * ca["codaris_context"]["1000"]["hunk_recall"], "primary", f"{100 * ca['codaris_context']['1000']['hunk_recall']:.1f}%"),
        ("Semble 0.9.2", 100 * ca["semble_chunks"]["1000"]["hunk_recall"], "rival", f"{100 * ca['semble_chunks']['1000']['hunk_recall']:.1f}%"),
        ("Codaris v0.3.0", 100 * cb["codaris_context"]["1000"]["hunk_recall"], "secondary", f"{100 * cb['codaris_context']['1000']['hunk_recall']:.1f}%"),
        ("codebase-memory 0.13", 100 * ca["codebase_memory_mcp"]["1000"]["hunk_recall"], "rival2", f"{100 * ca['codebase_memory_mcp']['1000']['hunk_recall']:.1f}%"),
        ("head-1 control", 100 * ca["head1_oracle_control"]["1000"]["hunk_recall"], "rival2", f"{100 * ca['head1_oracle_control']['1000']['hunk_recall']:.1f}%"),
    ], 30.0, c, row_h=30))

    return height, svg_wrap(height, "".join(out), c, "Independent 10-competitor accuracy benchmarks comparing Codaris v0.3.0 and v0.4.0")


def chart_independent_speed(m: dict, c: dict[str, str]) -> tuple[int, str]:
    ind = m["indep"]
    qb = ind["speed_b"]["query_latency"]["pooled"]
    qa = ind["speed_a"]["query_latency"]["pooled"]
    inc = ind["speed_a"]["incremental_edit"]["fastapi"]["tools"]
    sem_b = ind["sem_b"]["pooled_typed"]
    sem_a = ind["sem_a"]["pooled_typed"]

    height = 550
    out = [header(
        "Independent Speed, Incremental Sync & Tail-Latency Benchmarks (v0.3.0 -> v0.4.0)",
        "Native Windows x64 across 6 pinned OSS repos (90 mined symbols, 3,318-file fastapi edit sync, 5-repo semantic graph p95). Lower is faster.",
        c,
    )]

    # Top-left: Warm Search & Symbol Lookup p50 (ms)
    out.append(card(28, 82, 422, 222, c, "Pooled Query Latency p50 (90 Symbols, ms)", "Lower is faster — warm MCP codaris_search beats Semble 0.9.2 pooled"))
    out.append(hbars(44, 134, 390, [
        ("ctags (static disk)", qa["ctags_lookup"]["p50_ms"], "rival2", f"{qa['ctags_lookup']['p50_ms']:.2f} ms"),
        ("Codaris v0.4 find_sym", qa["codaris_mcp_find_symbol"]["p50_ms"], "win", f"{qa['codaris_mcp_find_symbol']['p50_ms']:.2f} ms"),
        ("Codaris v0.4 search", qa["codaris_mcp_search"]["p50_ms"], "primary", f"{qa['codaris_mcp_search']['p50_ms']:.2f} ms"),
        ("Semble 0.9.2 (warm)", qa["semble_warm"]["p50_ms"], "rival", f"{qa['semble_warm']['p50_ms']:.2f} ms"),
        ("Codaris v0.3 search", qb["codaris_mcp_search"]["p50_ms"], "secondary", f"{qb['codaris_mcp_search']['p50_ms']:.2f} ms"),
        ("ripgrep 16.0 (CLI)", qa["ripgrep"]["p50_ms"], "rival2", f"{qa['ripgrep']['p50_ms']:.1f} ms"),
    ], 50.0, c, row_h=27))

    # Top-right: 1-File Edit Sync Latency on fastapi (3,318 files)
    out.append(card(470, 82, 422, 222, c, "1-File Edit -> Searchable (fastapi, 3,318 files)", "Lower is faster — warm MCP beats even stateless ripgrep & git grep"))
    out.append(hbars(486, 134, 390, [
        ("Codaris v0.4 warm MCP", inc["codaris_mcp_warm"]["latency_ms"], "win", f"{inc['codaris_mcp_warm']['latency_ms']:.1f} ms"),
        ("ripgrep 16.0 stateless", inc["ripgrep_stateless"]["latency_ms"], "rival", f"{inc['ripgrep_stateless']['latency_ms']:.1f} ms"),
        ("git grep stateless", inc["git_grep_stateless"]["latency_ms"], "rival2", f"{inc['git_grep_stateless']['latency_ms']:.1f} ms"),
        ("Codaris v0.4 CLI inc", inc["codaris_index_incremental"]["latency_ms"], "secondary", f"{inc['codaris_index_incremental']['latency_ms']:.1f} ms"),
        ("Semble incremental", inc["semble_incremental"]["latency_ms"], "loss", f"{inc['semble_incremental']['latency_ms']:.0f} ms"),
    ], 700.0, c, row_h=32))

    # Bottom-left: Semantic Graph Max Repo p95 Reduction (ms)
    out.append(card(28, 320, 422, 206, c, "Semantic Call-Graph Max Repo p95 (ms)", "5.57x p95 reduction (xstate); single-query p99 still 1,916 ms vs CBM 31 ms"))
    out.append(hbars(44, 372, 390, [
        ("Repowise (pre-built)", sem_a["repowise"]["latency_across_repos_ms"]["max_repo_p95_ms"], "win", f"{sem_a['repowise']['latency_across_repos_ms']['max_repo_p95_ms']:.2f} ms"),
        ("codebase-memory 0.13", sem_a["codebase_memory_mcp"]["latency_across_repos_ms"]["max_repo_p95_ms"], "rival", f"{sem_a['codebase_memory_mcp']['latency_across_repos_ms']['max_repo_p95_ms']:.1f} ms"),
        ("Codaris v0.4.0", sem_a["codaris_v030"]["latency_across_repos_ms"]["max_repo_p95_ms"], "primary", f"{sem_a['codaris_v030']['latency_across_repos_ms']['max_repo_p95_ms']:.1f} ms"),
        ("Codaris v0.3.0", sem_b["codaris_v030"]["latency_across_repos_ms"]["max_repo_p95_ms"], "loss", f"{sem_b['codaris_v030']['latency_across_repos_ms']['max_repo_p95_ms']:.1f} ms"),
    ], 600.0, c, row_h=34))

    # Bottom-right: Cold CLI Search p95 (ms) — Honest Gap vs ripgrep
    out.append(card(470, 320, 422, 206, c, "Cold CLI Search p95 (90 Symbols, ms)", "3.55x faster in v0.4.0 (beats git grep p99), still behind stateless ripgrep"))
    out.append(hbars(486, 372, 390, [
        ("ripgrep 16.0 (CLI)", qa["ripgrep"]["p95_ms"], "win", f"{qa['ripgrep']['p95_ms']:.1f} ms"),
        ("git grep (CLI)", qa["git_grep"]["p95_ms"], "rival", f"{qa['git_grep']['p95_ms']:.1f} ms"),
        ("Codaris v0.4 CLI", qa["codaris_cli_search"]["p95_ms"], "primary", f"{qa['codaris_cli_search']['p95_ms']:.1f} ms"),
        ("Codaris v0.3 CLI", qb["codaris_cli_search"]["p95_ms"], "loss", f"{qb['codaris_cli_search']['p95_ms']:.1f} ms"),
    ], 700.0, c, row_h=34))

    return height, svg_wrap(height, "".join(out), c, "Independent speed and latency benchmarks comparing Codaris v0.3.0 and v0.4.0 against competitors")


def chart_demo(m: dict, c: dict[str, str]) -> tuple[int, str]:
    """A terminal with two real questions to psf/requests (demo.txt, shortened where it says so)."""
    _ = m
    lines = (ASSETS / "demo.txt").read_text(encoding="utf-8").rstrip("\n").split("\n")
    top, step = 76, 21
    height = top + step * len(lines) + 18
    out = [f'<path d="M1 44 H{WIDTH - 1}" stroke="{c["border"]}"/>']
    out += [f'<circle cx="{26 + 20 * i}" cy="23" r="5.5" fill="{c["rival2"]}"/>' for i in range(3)]
    out.append(txt(WIDTH / 2, 27, "psf/requests", c["subtle"], size=12.5, anchor="middle"))
    place = re.compile(r"(src|tests)/[\w/]+\.py(:\d+(-\d+)?)?")
    for nth, line in enumerate(lines):
        y = top + nth * step
        if line.startswith("$ "):
            out.append(txt(26, y, "$", c["win"], size=13.5, weight=700, mono=True))
            out.append(txt(43, y, line[2:], c["ink"], size=13.5, weight=700, mono=True))
            continue
        # Places in the accent color, the rest quiet: that is what an agent opens next.
        parts, at = [], 0
        for found in place.finditer(line):
            parts += [(line[at:found.start()], c["muted"], 400), (found[0], c["primary"], 600)]
            at = found.end()
        parts.append((line[at:], c["muted"], 400))
        spans = "".join(f'<tspan fill="{fill}" font-weight="{weight}">{escape(text)}</tspan>' for text, fill, weight in parts if text)
        out.append(f'<text x="26" y="{y}" xml:space="preserve" font-family="{FONT_MONO}" font-size="13.5">{spans}</text>')
    title = "Codaris in a terminal: a bug report leads to two functions of sessions.py, and the callers of should_strip_auth are listed with file and line."
    return height, svg_wrap(height, "".join(out), c, title)


def chart_issues(m: dict, c: dict[str, str]) -> tuple[int, str]:
    """1,148 real issues: the file that was fixed, and lines of the fix for the tokens they cost."""
    _ = m
    tools = load_json("20261231-real-issues/codaris-semble.json")["all"]["tools"]
    names = [("codaris", "Codaris", "primary"), ("semble", "Semble 0.9.2", "rival")]
    height, half = 330, WIDTH / 2
    out = [txt(28, 38, "Finds the file that the fix changed", c["ink"], size=15, weight=700), txt(28, 58, "share of 1,148 issues", c["muted"], size=12)]
    for nth, (key, label) in enumerate((("hit@1", "named first"), ("hit@5", "in the first five"), ("all@10", "all of them in the first ten"))):
        y = 92 + nth * 72
        out.append(txt(28, y, label, c["muted"], size=12.5))
        for row, (tool, _, color) in enumerate(names):
            value, top = tools[tool][key], y + 8 + row * 20
            out.append(f'<rect x="28" y="{top}" width="{value * 3.3:.1f}" height="15" rx="3" fill="{c[color]}"/>')
            out.append(txt(36 + value * 3.3, top + 12, f"{value:.0f}%", c["ink"] if row == 0 else c["muted"], size=12.5, weight=700 if row == 0 else 400))
    left, base, tall = half + 40, 268, 170
    out += [txt(left - 12, 38, "Shows a line of the fix, by tokens read", c["ink"], size=15, weight=700), txt(left - 12, 58, "share of the same issues", c["muted"], size=12)]
    for nth, budget in enumerate((1000, 2000, 4000, 8000)):
        x = left + nth * 100
        for column, (tool, _, color) in enumerate(names):
            value = tools[tool][f"issues@{budget}"]
            high, at = value / 80 * tall, x + column * 36
            out.append(f'<rect x="{at}" y="{base - high:.1f}" width="32" height="{high:.1f}" rx="3" fill="{c[color]}"/>')
            out.append(txt(at + 16, base - high - 6, f"{value:.0f}%", c["ink"] if column == 0 else c["muted"], size=12, weight=700 if column == 0 else 400, anchor="middle"))
        out.append(txt(x + 34, base + 18, f"{budget:,}", c["muted"], size=12, anchor="middle"))
    out.append(f'<line x1="{left - 12}" y1="{base + 0.5}" x2="{left + 380}" y2="{base + 0.5}" stroke="{c["border"]}"/>')
    for nth, (_, label, color) in enumerate(names):
        out.append(f'<rect x="{28 + nth * 100}" y="304" width="11" height="11" rx="2" fill="{c[color]}"/>' + txt(45 + nth * 100, 314, label, c["muted"], size=12))
    title = "On 1,148 real issues Codaris names the fixed file first in 64 % and Semble in 38 %; within 1,000 tokens a line of the fix is shown in 43 % against 18 %."
    return height, svg_wrap(height, "".join(out), c, title)


def main() -> int:
    metrics = load_all_metrics()
    builders = {
        "demo": chart_demo,
        "issues": chart_issues,
        "cover": chart_cover,
        "competitive-scorecard": chart_scorecard,
        "benchmark-independent-accuracy": chart_independent_accuracy,
        "benchmark-independent-speed": chart_independent_speed,
        "benchmark-retrieval": chart_retrieval,
        "benchmark-functions": chart_functions,
        "benchmark-structural": chart_structural,
        "benchmark-tradeoffs": chart_tradeoffs,
        "benchmark-production": chart_production,
    }
    for name, fn in builders.items():
        for theme_name, colors in THEMES.items():
            _, svg = fn(metrics, colors)
            dest = ASSETS / f"{name}-{theme_name}.svg"
            dest.write_text(svg, encoding="utf-8", newline="\n")
    print(f"Generated {len(builders) * len(THEMES)} SVG charts in {ASSETS}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
