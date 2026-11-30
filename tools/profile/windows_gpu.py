"""Read OS WDDM engine counters for the sampled processes."""
import ctypes as c
import re

class Value(c.Union):
    _fields_ = [("double",c.c_double),("raw",c.c_longlong)]

class Number(c.Structure):
    _fields_ = [("status",c.c_uint32),("value",Value)]

class Item(c.Structure):
    _fields_ = [("name",c.c_wchar_p),("number",Number)]

class GPU:
    def __init__(self):
        self.pdh=c.WinDLL("pdh")
        self.q=c.c_void_p()
        self.counters={}
        if self.pdh.PdhOpenQueryW(None,0,c.byref(self.q)): return
        for kind,path in {"engine":r"\GPU Engine(*)\Utilization Percentage","dedicated":r"\GPU Process Memory(*)\Dedicated Usage","shared":r"\GPU Process Memory(*)\Shared Usage"}.items():
            slot=c.c_void_p()
            if not self.pdh.PdhAddEnglishCounterW(self.q,c.c_wchar_p(path),0,c.byref(slot)):
                self.counters[kind]=slot
        self.pdh.PdhCollectQueryData(self.q)

    def snapshot(self):
        self.pdh.PdhCollectQueryData(self.q)
        values={}
        for kind,slot in self.counters.items():
            size,cnt=c.c_uint32(),c.c_uint32()
            self.pdh.PdhGetFormattedCounterArrayW(slot,0x200,c.byref(size),c.byref(cnt),None)
            if not size.value: continue
            buf=c.create_string_buffer(size.value)
            if self.pdh.PdhGetFormattedCounterArrayW(slot,0x200,c.byref(size),c.byref(cnt),buf): continue
            for item in c.cast(buf,c.POINTER(Item*cnt.value)).contents:
                match=re.match(r"pid_(\d+)_(.*)",item.name or "")
                if not match or item.number.status not in (0,1): continue
                pid=int(match[1])
                values.setdefault(pid,{}).setdefault(kind,{})[match[2]]=item.number.value.double
        return values

    def close(self):
        if self.q: self.pdh.PdhCloseQuery(self.q)

def group(values,pids):
    info={}
    for kind in ("engine","dedicated","shared"):
        sums={}
        for pid in pids:
            for name,v in values.get(pid,{}).get(kind,{}).items():
                sums[name]=sums.get(name,0)+v
        if sums and kind=="engine":
            info["busy_engine_percent"]=round(max(sums.values()),2)
            info["engines"]={name.split("_engtype_")[-1]:round(v,2) for name,v in sums.items() if v>0.02}
        elif sums: info[kind+"_mib"]=round(sum(sums.values())/2**20,2)
    return info
