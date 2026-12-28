"""Reproduce the seven-work report without embedding SFENs or published solutions."""
from argparse import ArgumentParser
import csv
from pathlib import Path
import hashlib
import json
import re
import subprocess
import os
import time

APP = Path(__file__).resolve().parents[1]
RT = APP.parent / "rust-tsume"
ORDER = ("z076", "z177", "z123", "z147", "z027", "z010", "z206")


def extract(path, anchor, pattern):
    s = (RT / "tests" / path).read_text().split(anchor, 1)[1]
    return re.search(pattern, s)[1]


def positions():
    boards = {k: s for k, _, s in csv.reader((RT / "bench/problems_core.tsv").open(), delimiter="\t")}
    pattern = r'Board::from_sfen\("([^"]+)"'
    boards["z177"] = extract("mudaai_tests.rs", "fn select_nominal_pv_z177_", pattern)
    boards["z123"] = extract("req008_z086_causal_tests.rs", "let z123_b =", pattern)
    return boards


def reference(k):
    if k in ("z076","z177","z027"):
        return extract("sakui_tests.rs", f"let {k} =", r'usi_line\("([^"]+)"')
    if k == "z123":
        return extract("req008_z086_causal_tests.rs","let z123_line =",r'usi_line\("([^"]+)"')
    if k == "z010":
        return extract("sakui_tests.rs","fn z010_midline_interposition_", r'usi_line\("([^"]+)"')
    return None


def run(cmd, timeout=75, env=None):
    t=time.monotonic()
    p=subprocess.run(cmd,text=True,capture_output=True,timeout=timeout,env=env)
    if p.returncode:
        raise RuntimeError(f"process exited with {p.returncode}: {p.stderr[:120]}")
    return p.stdout, round((time.monotonic()-t)*1000)


def divergence(pv, ref):
    if not pv or not ref:
        return None
    return next((i for i,(p,q) in enumerate(zip(pv, ref.split()),1) if p!=q),
                min(len(pv),len(ref.split()))+1 if len(pv)!=len(ref.split()) else None)


def fingerprint(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest() if text is not None else None


def check_inputs(boards, refs, manifest):
    if set(manifest["works"]) != set(ORDER):
        raise ValueError("expected exactly the seven benchmark IDs")
    for k in ORDER:
        for field, value in [("sfen", boards[k]), ("reference", refs[k])]:
            if fingerprint(value) != manifest["works"][k][field]:
                raise ValueError(f"{k}: {field} differs from {manifest['source']}")


def evaluate(k, sfen, args, ref):
    output,elapsed=run([APP / "target/release/ayazume",sfen,"--max","55","--nodes",str(args.nodes),"--ms","12000","--audit"]+ (["--eager"] if args.eager else []))
    data=dict(re.findall(r'\b(\w+)=([^\s]+)', output))
    if data.get("profile") != "TailV1":
        raise ValueError(f"{k}: unexpected rule profile")
    # Preserve multiplicities and surplus/hidden-tail labels, ignore traversal order.
    records = sorted(row for row in output.splitlines()
                     if row.startswith(("candidate ", "surplus-line ")))
    if len(records) != int(data.get("lines", 0)):
        raise ValueError(f"{k}: incomplete line output")
    lines=[row.split(" ",3)[3] for row in output.splitlines() if row.startswith("candidate ")]
    result=dict(id=k,verified=data["strict_dfpn"],status=data.get("enumeration",data.get("result")),length=data.get("length"),
                classes=data.get("classes"),lines=data.get("lines"),clean=len(lines) if "classes" in data else None,
                audit=data.get("audit"),has_ref=ref is not None,match=ref in lines if ref and "classes" in data else None,
                visits=data.get("visits"),elapsed_ms=elapsed)
    proposal=next((row.split(" pv=")[1] for row in output.splitlines() if row.startswith("proposal=") and " pv=" in row), None)
    result.update(proposal=data.get("proposal"), displayed=int(data["plies"]) if "plies" in data else None, exact=proposal==ref if ref and proposal else None)
    result.update(reason=data.get("reason"), exact_length=data.get("exact_length"),
                  lower_exclusive=data.get("lower_exclusive"),
                  lines_sha256=fingerprint("\n".join(records)) if records else None,
                  proposal_sha256=fingerprint(proposal))
    if args.bench_one:
        cfg = {k:v for k,v in os.environ.items() if not k.startswith("RT_")}
        cfg.update(RT_TT_ENGINE="1", RT_BENCH_DEADLINE_MS="12000",
                   RT_BENCH_VISIT_BUDGET=str(args.nodes), RT_BENCH_SFEN=sfen,
                   RT_BENCH_PRINT_PV="1")
        try:
            out,ms=run([args.bench_one],timeout=30,env=cfg)
            row=next((x.split("\t") for x in out.splitlines() if x.startswith("FILTERED_PV\t")),None)
            pv=row[-1] if row else None
            result["rt"]=dict(elapsed_ms=ms,length=len(pv.split()) if pv else None,
                              replay="verified=1" in row if row else None,
                              match=pv==ref if pv and ref else None, first_diff=divergence(pv.split() if pv else [], ref))
        except subprocess.TimeoutExpired:
            result["rt"]=dict(status="Timeout")
    if args.kagero:
        out,ms=run([args.kagero,"--sfen",sfen,"--shortest","--nodes",str(args.nodes),"--threads","1","--tt-mb","8","--time-ms","12000","--json"])
        kg=json.loads(out)
        result["kagero"]={key:{f:v for f,v in kg[key].items() if f in ("status","plies")} for key in ("strict","convention")}
        result["kagero"]["elapsed_ms"]=ms
        pv=kg["convention"].get("pv_usi")
        result["kagero"]["match"]=pv==ref.split() if pv and ref else None
        result["kagero"]["first_diff"]=divergence(pv,ref)
    return result


if __name__=="__main__":
    parser=ArgumentParser()
    parser.add_argument("--nodes",type=int,default=1_000_000)
    parser.add_argument("--eager",action="store_true")
    parser.add_argument("--kagero")
    parser.add_argument("--bench-one")
    parser.add_argument("--only",nargs="+",choices=ORDER)
    args=parser.parse_args()
    boards=positions()
    refs={k:reference(k) for k in ORDER}
    manifest=json.loads((APP / "bench/inputs.json").read_text())
    check_inputs(boards, refs, manifest)
    for k in args.only or ORDER:
        try:
            row=evaluate(k,boards[k],args,refs[k])
        except subprocess.TimeoutExpired:
            row=dict(id=k,status="Timeout")
        print(json.dumps(dict(nodes=args.nodes,eager=args.eager,profile="TailV1",max_plies=55,ms=12000,audit_requested=True,**row)),flush=True)
