"""Profile the installed mobile client in a disposable simulator with a local authenticated peer."""
import ctypes, http.client, http.server, json, os, platform, re, ssl, subprocess, sys, threading, time
from pathlib import Path
import psutil
from collect import command, inventory

kind,agent,signal,output=sys.argv[1:]
work=Path(os.environ["RUNNER_TEMP"])/"mobile-qa"
out={"system":inventory(),"events":[],"samples":[],"complete":False}
cfg={}
motion=work/"motion"
motion.write_text("static")
lock=threading.Lock()
done=threading.Event()
children=[]
agent_ready=threading.Event()
def proc(args,**env):
    p=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,env={**os.environ,**env})
    children.append(p);return p
def cli(*args):return command(list(args))
def adb(*args):return cli("adb","shell",*args)

class Gateway(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args):pass
    def reply(self,c,t,b):
        self.send_response(c);self.send_header("Content-Type",t);self.send_header("Content-Length",str(len(b)));self.end_headers()
        self.wfile.write(b)
    def route(self):
        body=self.rfile.read(int(self.headers.get("Content-Length") or 0))
        path=self.path.split("?",1)[0]
        if path=="/qa/drive.js":
            return self.reply(200,"text/javascript",Path(__file__).with_name("mobile-drive.js").read_bytes())
        if path=="/qa/fixture":
            return self.reply(200,"application/json",json.dumps(cfg).encode())
        if path=="/qa/event":
            item=json.loads(body);item={k:v for k,v in item.items() if k in ("failure","phase","observation","width","height","frames","bytes","decoder")}
            item["at"]=round(time.time()*1000)
            with lock:out["events"].append(item)
            if item.get("phase","").startswith(("static-","scroll-")):motion.write_text(item["phase"].split("-")[0])
            if "phase" in item or "failure" in item: print(item,flush=True)
            if item.get("phase")=="done" or "failure" in item:done.set()
            return self.reply(200,"application/json",b"{}")
        c=http.client.HTTPConnection("127.0.0.1",sport,timeout=65)
        try:
            hs={k:v for k,v in self.headers.items() if k.lower() in ("origin","accept","content-type","authorization")}
            c.request(self.command,self.path,body=body,headers=hs)
            r=c.getresponse(); data=r.read()
            if path=="/" and r.status==200: data=data.replace(b"</body>",b'<script defer src="/qa/drive.js"></script></body>')
            return self.reply(r.status,r.getheader("Content-Type") or "application/octet-stream",data)
        finally:c.close()
    do_POST=do_GET=do_PUT=do_DELETE=route

def host_events():
    identity=code=None
    for l in h.stdout:
        try:e=json.loads(l)
        except ValueError:continue
        if e.get("event")=="ready": identity=e.get("directory_identity");code=e.get("directory_code")
        elif e.get("event")=="directory" and e.get("status")=="online":
            cfg.update(device=e["device"],code=code,identity=identity); agent_ready.set()
        elif e.get("event")=="request":
            h.stdin.write(json.dumps(dict(command="decide",request=e["request"],decision="view",capabilities=0))+"\n");h.stdin.flush()

def android_sample():
    lines=adb("ps","-A","-o","PID,NAME,ARGS").splitlines()[1:]
    rootpid=adb("pidof","-s","dev.nexdesk.nexdesk_desktop").strip()
    ids={rootpid:"app"} if rootpid.isdecimal() else {}
    for l in lines:
        parts=l.split(None,2)
        if len(parts)<2 or not parts[0].isdecimal():continue
        if parts[1]=="dev.nexdesk.nexdesk_desktop": ids[parts[0]]="app"
        elif re.search(r'webview.*(?:sandboxed_process|privileged_process)',l,re.I):ids[parts[0]]="webview"
    vals={}
    for pid,name in ids.items():
        report=adb("dumpsys","meminfo",pid)
        match=re.search(r'TOTAL PSS:\s*([\d,]+)',report) or re.search(r'^\s*TOTAL\s+([\d,]+)',report,re.M)
        if match: vals[name]=vals.get(name,0)+int(match[1].replace(",",""))*1024
    return vals

def ios_sample():
    results={}
    for p in [app,*sim.children(recursive=True)]:
        if p.pid==app.pid and "app" in results:continue
        try:
            name=p.name()
            if p.pid==app.pid:k="app"
            elif "com.apple.WebKit." in name:k=name
            else:continue
            buf=(ctypes.c_uint64*3)()
            if lib.profile_memory(p.pid,buf)==0:results[k]=results.get(k,0)+int(buf[0])
        except psutil.Error:pass
    return results

try:
    env={"NEXDESK_DATA_DIR":str(work/"temp-data"),"NEXDESK_CREDENTIAL_NAMESPACE":"isolated-mobile"}
    s=proc([signal],**env,NEXDESK_SIGNAL_LISTEN="127.0.0.1:0",NEXDESK_SIGNAL_DB=str(work/"directory.sqlite"),NEXDESK_WEB_ROOT=str(Path("apps/web/dist").resolve()),NEXDESK_SIGNAL_ORIGIN="https://localhost:54361")
    addr=json.loads(s.stdout.readline())["listen"];assert addr.startswith("127.0.0.1:");sport=int(addr.split(":")[-1])
    h=proc([agent,"host","--listen","127.0.0.1:0","--directory","http://"+addr,"--volatile","--codec","h264"],**env,NEXDESK_SYNTHETIC_SCROLL=str(motion))
    threading.Thread(target=host_events,daemon=True).start()
    if not agent_ready.wait(25): raise RuntimeError("local fixture did not register")
    server=http.server.ThreadingHTTPServer(("127.0.0.1",54361),Gateway);context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(str(work/"localhost.crt"),str(work/"localhost.key"));server.socket=context.wrap_socket(server.socket,server_side=True)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    if kind=="ios":
        dylib=work/"rusage.dylib"
        subprocess.run(["clang","-dynamiclib",str(Path(__file__).with_name("memory.c")),"-o",str(dylib)],check=True)
        lib=ctypes.CDLL(str(dylib))
        result=cli("xcrun","simctl","launch",os.environ["SIM_DEVICE_FOR_QA"],"dev.nexdesk.nexdeskDesktop")
        app=psutil.Process(int(result.strip().split()[-1]))
        sim=next(p for p in app.parents() if p.name()=="launchd_sim")
    else:
        print(adb("am","start","-n","dev.nexdesk.nexdesk_desktop/.MainActivity"),flush=True)
    until=time.monotonic()+155
    while time.monotonic()<until:
        item=android_sample() if kind=="android" else ios_sample()
        out["samples"].append({"at":int(time.time()*1000),"bytes_by_process":item})
        if done.wait(0.8):break
    out["complete"]=any(e.get("phase")=="done" for e in out["events"])
    if not out["complete"]:
        raise RuntimeError("mobile scenario incomplete")
finally:
    Path(output).write_text(json.dumps(out),encoding="utf8")
    for child in reversed(children):
        child.terminate()
        try:child.wait(timeout=2)
        except subprocess.TimeoutExpired:child.kill()
