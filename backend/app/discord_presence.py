"""Optional Discord IPC Rich Presence, without account tokens or credentials."""
import ctypes
import json
import logging
import os
import re
import struct
import threading
import time
import uuid
from pathlib import Path
from . import config
from sqlalchemy.exc import SQLAlchemyError

CONFIG_PATH = Path(__file__).resolve().parents[2] / '.local' / 'discord.json'
stop_event = threading.Event()
thread = None
logger = logging.getLogger("uvicorn.error")

def settings():
    try:
        v = json.loads(CONFIG_PATH.read_text(encoding='utf-8-sig'))
        if not v.get('enabled') or not re.fullmatch(r'\d{17,22}', str(v.get('application_id',''))):
            return None
        asset = str(v.get('image_key','kass_logo'))
        if not re.fullmatch(r'[a-z0-9_-]{1,64}', asset):
            return None
        return str(v['application_id']), asset
    except (OSError, ValueError, TypeError):
        return None

def public_cover(url):
    from urllib.parse import urlsplit
    import ipaddress
    try:
        value=urlsplit(url or '')
        if value.scheme!='https' or not value.hostname or value.username or value.password:
            return None
        host=value.hostname.lower()
        if host in {'localhost','localhost.localdomain'} or host.endswith(('.local','.localhost')):
            return None
        try:
            if not ipaddress.ip_address(host).is_global:return None
        except ValueError:
            pass
        return url
    except ValueError:
        return None

def activity(asset, track=None, playback=None, epoch=None, monotonic=None):
    if track is None or playback is None:
        return {'details':'La tua musica, a modo tuo.',
                'assets':{'large_image':asset,'large_text':'Kass · La tua musica'}}
    now=time.time() if epoch is None else epoch
    clock=time.monotonic() if monotonic is None else monotonic
    playing=bool(playback['playing'])
    duration=max(0,float(track.duration or 0))
    position=min(duration,max(0,float(playback['position'])+(max(0,clock-playback['updated']) if playing else 0)))
    from .media import youtube_cover
    image=public_cover(track.cover_url) or public_cover(youtube_cover(track.youtube_id)) or asset
    artist=str(track.artist or 'Artista sconosciuto')[:100]
    value={'type':2,'details':str(track.title or 'Brano senza titolo')[:128],
           'state':artist if playing else (artist+' · In pausa')[:128],
           'assets':{'large_image':image,'large_text':str(track.title or 'Kass')[:128],
                     'small_image':asset,'small_text':'Kass'}}
    if playing and duration>0:
        start=round(now-position)
        value['timestamps']={'start':start,'end':start+round(duration)}
    return value

def changed(previous, value):
    if previous is None or value is None:return previous!=value
    old={k:v for k,v in previous.items() if k!='timestamps'}
    new={k:v for k,v in value.items() if k!='timestamps'}
    if old!=new:return True
    a=previous.get('timestamps');b=value.get('timestamps')
    if bool(a)!=bool(b):return True
    return bool(a and abs(a['start']-b['start'])>2)


def frame(opcode, payload):
    raw=json.dumps(payload,ensure_ascii=False,separators=(',',':')).encode('utf-8')
    return struct.pack('<II',opcode,len(raw))+raw

class Pipe:
    def __init__(self):
        import msvcrt
        from ctypes import wintypes
        self.file=None
        for n in range(10):
            try:
                self.file=open(r'\\.\pipe\discord-ipc-'+str(n),'r+b',buffering=0)
                break
            except OSError:
                continue
        if self.file is None:
            raise OSError('Discord non disponibile')
        self.handle=msvcrt.get_osfhandle(self.file.fileno())
        self.peek=ctypes.WinDLL('kernel32',use_last_error=True).PeekNamedPipe
        self.peek.argtypes=[wintypes.HANDLE,ctypes.c_void_p,wintypes.DWORD,ctypes.c_void_p,ctypes.POINTER(wintypes.DWORD),ctypes.c_void_p]
        self.peek.restype=wintypes.BOOL
    def read(self,n):
        deadline=time.monotonic()+4
        while not stop_event.is_set():
            size=ctypes.c_ulong()
            if not self.peek(self.handle,None,0,None,ctypes.byref(size),None):
                raise OSError('Connessione Discord chiusa')
            if size.value>=n:
                data=self.file.read(n)
                if len(data)!=n:raise OSError('Risposta incompleta')
                return data
            if time.monotonic()>deadline:raise TimeoutError('Discord non risponde')
            stop_event.wait(.05)
        raise OSError('Arresto')
    def send(self,opcode,payload):
        self.file.write(frame(opcode,payload))
    def receive(self):
        while True:
            opcode,size=struct.unpack('<II',self.read(8))
            if size>65536:raise ValueError('Risposta Discord troppo grande')
            payload=json.loads(self.read(size))
            if opcode==3:
                self.send(4,payload)
                continue
            if opcode==2:raise OSError('Discord ha chiuso la connessione')
            if payload.get('evt')=='ERROR':raise ValueError('Discord ha rifiutato la presenza')
            return payload
    def close(self):
        if self.file:self.file.close()

def run():
    pipe=None
    connected=None
    last=None
    last_sent=0
    try:
        while not stop_event.is_set():
            cfg=settings()
            if not cfg:
                if pipe:pipe.close();pipe=None
                connected=None;last=None
                stop_event.wait(3)
                continue
            try:
                if connected!=cfg or pipe is None:
                    if pipe:pipe.close()
                    pipe=Pipe();pipe.send(0,{'v':1,'client_id':cfg[0]});pipe.receive()
                    connected=cfg;last=None;last_sent=0
                    logger.info("Kass Discord: collegamento IPC accettato.")
                from .now_playing import states
                from .db import SessionLocal, Track
                recent=[dict(s) for s in list(states.values()) if time.monotonic()-s['updated']<8]
                playback=max(recent,key=lambda s:s['updated']) if recent else None
                value=None
                if playback:
                    with SessionLocal() as db:
                        track=db.get(Track,playback['track_id']) if playback.get('track_id') else None
                        value=activity(cfg[1],track,playback)
                if (last_sent==0 or changed(last,value)) and time.monotonic()-last_sent>=15:
                    nonce=str(uuid.uuid4())
                    pipe.send(1,{'cmd':'SET_ACTIVITY','args':{'pid':os.getpid(),'activity':value},'nonce':nonce})
                    reply=pipe.receive()
                    if reply.get('nonce')!=nonce:raise ValueError('Risposta Discord inattesa')
                    last=value;last_sent=time.monotonic()
                    logger.info("Kass Discord: presenza musicale accettata." if value else "Kass Discord: presenza rimossa.")
                stop_event.wait(3)
            except (OSError, ValueError, TypeError, KeyError, SQLAlchemyError) as exc:
                logger.warning("Kass Discord: collegamento non disponibile (%s).", type(exc).__name__)
                if pipe:pipe.close();pipe=None
                connected=None;last=None
                stop_event.wait(15)
    finally:
        if pipe:pipe.close()

def start():
    global thread
    if os.name!='nt' or not config.LOCAL_DESKTOP_MODE:return
    if thread and thread.is_alive():return
    stop_event.clear()
    thread=threading.Thread(target=run,name='Kass Discord',daemon=True)
    thread.start()

def stop():
    stop_event.set()
    if thread:thread.join(timeout=1)
