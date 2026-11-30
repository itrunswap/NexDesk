"""Measure the actual GUI including its own child processes, apart from the fixture."""
import argparse
import ctypes
import json
import os
import platform
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

import psutil

OS = platform.system()
MIB = 1024**2
LIB = None


def command(args):
    p = subprocess.run(args, capture_output=True, text=True, timeout=20)
    return p.stdout.strip()


def inventory():
    info = {"os": platform.platform(), "arch": platform.machine(), "cores": psutil.cpu_count(),
            "ram_gib": round(psutil.virtual_memory().total / 1024**3, 2)}
    if OS == "Darwin":
        info["cpu"] = command(["sysctl","-n","machdep.cpu.brand_string"])
        info["graphics"] = command(["system_profiler","SPDisplaysDataType","-detailLevel","mini"])
    elif OS == "Linux":
        info["cpu"] = next((l.split(":",1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines() if l.startswith("model name")), "")
        try: info["graphics"] = command(["glxinfo","-B"])
        except OSError: pass
    else:
        info["cpu"] = platform.processor()
        try: info["graphics"] = command(["powershell","-NoProfile","-Command","Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name"])
        except OSError: pass
    return info


def tree(root):
    try: return [root, *root.children(recursive=True)]
    except psutil.Error: return []


def measure(process, previous):
    result = {"rss":0, "memory":0, "cpu_seconds":0, "read":0, "write":0, "threads":0, "procs":0, "by_name":{}}
    for p in tree(process):
        try:
            with p.oneshot():
                t = p.cpu_times()
                rss = p.memory_info()
                result["rss"] += rss.rss
                result["procs"] += 1
                result["threads"] += p.num_threads()
                key = (p.pid, p.create_time())
                rd, wr = 0, 0
                if OS == "Darwin":
                    fields = (ctypes.c_uint64 * 3)()
                    if LIB.profile_memory(p.pid, fields) != 0: continue
                    mem, rd, wr = fields
                elif OS == "Linux":
                    mem = p.memory_full_info().pss
                    io = p.io_counters()
                    rd, wr = io.read_bytes, io.write_bytes
                else:
                    mem = rss.private
                    io = p.io_counters()
                    rd, wr = io.read_bytes, io.write_bytes
                result["memory"] += mem
                n = p.name()
                result["by_name"][n] = result["by_name"].get(n,0) + mem
                cur = (t.user+t.system, rd, wr)
                if key in previous:
                    last = previous[key]
                    for name, value, old in zip(("cpu_seconds","read","write"),cur,last):
                        result[name] += max(0,value-old)
                previous[key] = cur
        except (psutil.Error, OSError):
            continue
    return result


def read_events(path):
    if not path.exists(): return []
    events = []
    for line in path.read_text(errors="replace").splitlines():
        try: events.append(json.loads(line))
        except ValueError: pass
    return events


def run(opts):
    global LIB
    exe = Path(opts.exe).resolve(strict=True)
    target = Path(opts.output).resolve()
    target.parent.mkdir(parents=True,exist_ok=True)
    agent = exe.with_name("nexdesk-agent" + (".exe" if OS=="Windows" else ""))
    out = {"system": inventory(), "metric": {"Darwin":"physical footprint","Linux":"PSS","Windows":"private committed bytes"}[OS],
           "sample_interval_seconds":0.5,"events":[],"samples":[]}
    rootdir = exe.parents[2] if OS=="Darwin" else exe.parent
    out["bundle_mib"] = round(sum(f.stat().st_size for f in rootdir.rglob("*") if f.is_file() and not f.is_symlink() and "obj" not in f.parts)/MIB,1)
    with tempfile.TemporaryDirectory(prefix="nexdesk-bench-") as name:
        work = Path(name)
        if OS=="Darwin":
            dylib = work/"memory.dylib"
            subprocess.run(["clang","-dynamiclib",str(Path(__file__).with_name("memory.c")),"-o",str(dylib)],check=True)
            LIB = ctypes.CDLL(str(dylib))
            LIB.profile_memory.argtypes = [ctypes.c_int,ctypes.POINTER(ctypes.c_uint64)]
        env = dict(os.environ,NEXDESK_BENCH_DIR=name, NEXDESK_DATA_DIR=str(work/"gui"),
                   NEXDESK_CREDENTIAL_NAMESPACE="qa-"+uuid.uuid4().hex)
        (work/"gui").mkdir()
        directory = None
        (work/"motion").write_text("static")
        ready = threading.Event()
        flags = subprocess.CREATE_NO_WINDOW if OS=="Windows" else 0
        fixture = None
        gui = None
        old = [{},{}]
        try:
            origin = "http://127.0.0.1:54000"
            if opts.directory_exe:
                directory = subprocess.Popen([str(Path(opts.directory_exe).resolve(strict=True))],
                    stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,creationflags=flags,
                    env=dict(env,NEXDESK_SIGNAL_LISTEN="127.0.0.1:0",NEXDESK_SIGNAL_DB=str(work/"directory.sqlite")))
                entry=json.loads(directory.stdout.readline())
                assert entry["event"]=="ready" and entry["listen"].startswith("127.0.0.1:")
                origin="http://"+entry["listen"]
            schema=(Path(__file__).resolve().parents[2]/"crates/nexdesk-store/src/lib.rs").read_text(encoding="utf8")
            schema="CREATE TABLE IF NOT EXISTS desktop_preferences ("+schema.split("CREATE TABLE IF NOT EXISTS desktop_preferences (",1)[1].split(");",1)[0]+")"
            with sqlite3.connect(work/"gui"/"desktop.sqlite3") as db:
                db.execute(schema)
                db.execute("INSERT INTO desktop_preferences VALUES (1,1,?,0,'',53980,'','',0,'','auto',30)",(origin,))
            db.close()
            out["directory_running"]=bool(directory)
            if not opts.idle_only:
                fixture = subprocess.Popen([str(agent),"host","--listen","127.0.0.1:0","--volatile","--codec","h264","--fps","30"],
                    stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,
                    env=dict(env,NEXDESK_DATA_DIR=str(work/"fixture"),NEXDESK_SYNTHETIC_SCROLL=str(work/"motion")),creationflags=flags)
                def messages():
                    for line in fixture.stdout:
                        try: e=json.loads(line)
                        except ValueError: continue
                        if e.get("event")=="ready":
                            (work/"fixture.json").write_text(json.dumps({k:e[k] for k in ("port","code","identity")}))
                            ready.set()
                        if e.get("event")=="request":
                            answer={"command":"decide","request":e["request"],"decision":"view","capabilities":0}
                            try: fixture.stdin.write(json.dumps(answer)+"\n"); fixture.stdin.flush()
                            except (BrokenPipeError,OSError): return
                threading.Thread(target=messages,daemon=True).start()
                if not ready.wait(22): raise RuntimeError("isolated host did not start")
            start = time.time()
            out["launch_ms"] = int(start*1000)
            gui = subprocess.Popen([str(exe)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            viewer = psutil.Process(gui.pid)
            sender = psutil.Process(fixture.pid) if fixture else None
            gpu = None
            if OS=="Windows":
                from windows_gpu import GPU, group
                gpu = GPU()
            prev = time.monotonic()
            seen = {}
            next_tick = prev
            while True:
                now = time.monotonic()
                sample = {"ms":int(time.time()*1000),"dt":round(now-prev,5),
                          "viewer":measure(viewer,old[0])}
                if sender: sample["fixture"]=measure(sender,old[1])
                if gpu:
                    entries = gpu.snapshot()
                    sample["viewer"]["gpu"]=group(entries,[p.pid for p in tree(viewer)])
                    if sender: sample["fixture"]["gpu"]=group(entries,[p.pid for p in tree(sender)])
                out["samples"].append(sample)
                prev = now
                events = read_events(work/"stages.jsonl")
                if OS=="Darwin" and events and not opts.idle_only:
                    tag=next((e for e in reversed(events) if "phase" in e),{})
                    label=tag.get("phase","")
                    if label in ("idle","static-2160","scroll-2160","disconnected-2160") and sample["ms"]-tag["at"]>12500 and label not in out.setdefault("vmmap",{}):
                        out["vmmap"][label]=[]
                        def maps(label=label):
                            try:
                                report=command(["vmmap","-summary",str(viewer.pid)])
                                out["vmmap"][label]=[l.strip() for l in report.splitlines() if any(t in l for t in (
                                    "Physical footprint","IOSurface","CoreAnimation","IOKit","MALLOC_LARGE","MALLOC_MEDIUM","MALLOC_SMALL","VM_ALLOCATE","Metal","CoreVideo","TOTAL"))]
                            except (OSError,subprocess.TimeoutExpired): pass
                        threading.Thread(target=maps,daemon=True).start()
                if not opts.idle_only:
                    for e in events:
                        if e.get("phase") and e["at"] not in seen:
                            seen[e["at"]]=True
                            print(e["phase"],flush=True)
                    if any(e.get("failure") for e in events): raise RuntimeError(next(e["failure"] for e in events if e.get("failure")))
                    if any(e.get("phase")=="done" for e in events): break
                elif time.time()-start>=32: break
                if gui.poll() is not None: raise RuntimeError("GUI exited: "+str(gui.returncode))
                if time.time()-start > 395: raise RuntimeError("stage deadline exceeded")
                if not events and not opts.idle_only and time.time()-start>35: raise RuntimeError("missing Flutter first-paint marker")
                next_tick += 0.5
                time.sleep(max(0,next_tick-time.monotonic()))
            out["complete"]=True
            if gpu: gpu.close()
        except Exception as error:
            out.update(complete=False,error=str(error))
        finally:
            out["events"]=read_events(work/"stages.jsonl")
            for child in [gui,fixture,directory]:
                if child and child.poll() is None:
                    try: owned=tree(psutil.Process(child.pid))
                    except psutil.Error: continue
                    for p in reversed(owned):
                        try: p.terminate()
                        except psutil.Error: pass
                    _, alive=psutil.wait_procs(owned,timeout=4)
                    for p in alive:
                        try: p.kill()
                        except psutil.Error: pass
            target.write_text(json.dumps(out,ensure_ascii=False),encoding="utf8")
    if not out["complete"]: sys.exit(out.get("error","incomplete"))


parser=argparse.ArgumentParser()
parser.add_argument("exe")
parser.add_argument("output")
parser.add_argument("--idle-only",action="store_true")
parser.add_argument("--directory-exe")
if __name__=="__main__": run(parser.parse_args())
