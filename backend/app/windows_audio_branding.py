"""Brand only this installation's Windows audio sessions; volume is never changed."""
import ctypes as C
from ctypes import wintypes as W
from contextlib import contextmanager
import os
from pathlib import Path
import threading
import uuid

ROOT = Path(__file__).resolve().parents[2]
_stop = threading.Event()
_thread = None

class GUID(C.Structure):
    _fields_ = [("raw", C.c_ubyte * 16)]
    def __init__(self, value):
        super().__init__()
        self.raw[:] = uuid.UUID(value).bytes_le

class ProcessEntry(C.Structure):
    _fields_ = [("dwSize",W.DWORD),("cntUsage",W.DWORD),("th32ProcessID",W.DWORD),
                ("th32DefaultHeapID",C.c_size_t),("th32ModuleID",W.DWORD),
                ("cntThreads",W.DWORD),("th32ParentProcessID",W.DWORD),
                ("pcPriClassBase",W.LONG),("dwFlags",W.DWORD),("szExeFile",W.WCHAR*260)]

def owned_processes():
    k = C.WinDLL("kernel32", use_last_error=True)
    k.CreateToolhelp32Snapshot.restype = W.HANDLE
    k.CreateToolhelp32Snapshot.argtypes = [W.DWORD,W.DWORD]
    k.Process32FirstW.argtypes = [W.HANDLE,C.POINTER(ProcessEntry)]
    k.Process32NextW.argtypes = [W.HANDLE,C.POINTER(ProcessEntry)]
    k.OpenProcess.argtypes = [W.DWORD,W.BOOL,W.DWORD]
    k.OpenProcess.restype = W.HANDLE
    k.QueryFullProcessImageNameW.argtypes = [W.HANDLE,W.DWORD,W.LPWSTR,C.POINTER(W.DWORD)]
    k.CloseHandle.argtypes = [W.HANDLE]
    snapshot = k.CreateToolhelp32Snapshot(2,0)
    if snapshot == C.c_void_p(-1).value:
        return set()
    entries = {}
    try:
        row = ProcessEntry(); row.dwSize = C.sizeof(row)
        more = k.Process32FirstW(snapshot,C.byref(row))
        while more:
            entries[row.th32ProcessID] = (row.th32ParentProcessID,row.szExeFile)
            more = k.Process32NextW(snapshot,C.byref(row))
    finally:
        k.CloseHandle(snapshot)
    roots = set()
    for pid, (_, name) in entries.items():
        if name.lower() != "kass.exe":
            continue
        handle = k.OpenProcess(0x1000,False,pid)
        if not handle:
            continue
        try:
            buffer = C.create_unicode_buffer(32768); size = W.DWORD(len(buffer))
            if k.QueryFullProcessImageNameW(handle,0,buffer,C.byref(size)) and Path(buffer.value).resolve() == (ROOT/"Kass.exe").resolve():
                roots.add(pid)
        finally:
            k.CloseHandle(handle)
    owned = set(roots)
    while True:
        children = {pid for pid,(parent,_) in entries.items() if parent in owned}
        if children <= owned:
            return owned
        owned.update(children)

def call(pointer, index, types=(), args=()):
    table = C.cast(pointer,C.POINTER(C.POINTER(C.c_void_p))).contents
    method = C.WINFUNCTYPE(C.c_long,C.c_void_p,*types)(table[index])
    result = method(pointer,*args)
    if result < 0:
        raise OSError(f"Windows audio HRESULT {result & 0xffffffff:08x}")
    return result

@contextmanager
def out_interface(function):
    pointer = C.c_void_p()
    function(C.byref(pointer))
    try:
        yield pointer
    finally:
        if pointer.value:
            call(pointer,2)

def string_value(pointer,index,ole):
    value = C.c_void_p()
    call(pointer,index,(C.POINTER(C.c_void_p),),(C.byref(value),))
    try:
        return C.wstring_at(value) if value.value else ""
    finally:
        if value.value:
            ole.CoTaskMemFree(value)

def apply():
    owned = owned_processes()
    if not owned or not (ROOT/"Kass.ico").is_file():
        return []
    ole = C.OleDLL("ole32")
    ole.CoInitializeEx.argtypes = [C.c_void_p,W.DWORD]
    ole.CoCreateInstance.argtypes = [C.POINTER(GUID),C.c_void_p,W.DWORD,C.POINTER(GUID),C.POINTER(C.c_void_p)]
    ole.CoTaskMemFree.argtypes = [C.c_void_p]
    hr = ole.CoInitializeEx(None,0)
    if hr < 0:
        raise OSError("COM audio non disponibile")
    changed = []
    try:
        cls = GUID("BCDE0395-E52F-467C-8E3D-C4579291692E")
        iid = GUID("A95664D2-9614-4F35-A746-DE8DB63617E6")
        manager_iid = GUID("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F")
        control_iid = GUID("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D")
        def create(out):
            result=ole.CoCreateInstance(C.byref(cls),None,1,C.byref(iid),out)
            if result<0: raise OSError("Endpoint audio non disponibile")
        with out_interface(create) as enumerator:
            with out_interface(lambda out:call(enumerator,3,(C.c_int,W.DWORD,C.POINTER(C.c_void_p)),(0,1,out))) as devices:
                count = W.UINT(); call(devices,3,(C.POINTER(W.UINT),),(C.byref(count),))
                for i in range(count.value):
                    try:
                        with out_interface(lambda out:call(devices,4,(W.UINT,C.POINTER(C.c_void_p)),(i,out))) as device:
                            with out_interface(lambda out:call(device,3,(C.POINTER(GUID),W.DWORD,C.c_void_p,C.POINTER(C.c_void_p)),(C.byref(manager_iid),23,None,out))) as manager:
                                with out_interface(lambda out:call(manager,5,(C.POINTER(C.c_void_p),),(out,))) as sessions:
                                    total=C.c_int();call(sessions,3,(C.POINTER(C.c_int),),(C.byref(total),))
                                    for j in range(total.value):
                                        with out_interface(lambda out:call(sessions,4,(C.c_int,C.POINTER(C.c_void_p)),(j,out))) as session:
                                            with out_interface(lambda out:call(session,0,(C.POINTER(GUID),C.POINTER(C.c_void_p)),(C.byref(control_iid),out))) as control:
                                                pid=W.DWORD();call(control,14,(C.POINTER(W.DWORD),),(C.byref(pid),))
                                                if pid.value not in owned:continue
                                                icon=str(ROOT/"Kass.ico")
                                                if string_value(control,6,ole)!=icon:
                                                    call(control,7,(W.LPCWSTR,C.c_void_p),(icon,None))
                                                if string_value(control,4,ole)!="Kass":
                                                    call(control,5,(W.LPCWSTR,C.c_void_p),("Kass",None))
                                                changed.append({"pid":pid.value,"name":string_value(control,4,ole),"icon":string_value(control,6,ole)})
                    except OSError:
                        # A disconnected output is retried on the next pass.
                        continue
    finally:
        ole.CoUninitialize()
    return changed

def _run():
    while not _stop.is_set():
        try:
            apply()
        except (OSError,ValueError):
            pass
        _stop.wait(3)

def start():
    global _thread
    if os.name!="nt" or (_thread and _thread.is_alive()):return
    _stop.clear()
    _thread=threading.Thread(target=_run,name="kass-audio-branding",daemon=True)
    _thread.start()

def stop():
    _stop.set()
    if _thread:
        _thread.join(timeout=4)

if __name__=="__main__":
    print(apply())
