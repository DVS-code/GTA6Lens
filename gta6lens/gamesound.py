# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Records what one program plays, and nothing else on the PC, to a WAV file
(Windows' process loopback; Windows 10 2004 or newer).

    s = GameSound(pid, path)
    if s.start(): ...; s.stop()      # s.epoch: time.perf_counter() at the file's first sample
"""
from __future__ import annotations

import array
import ctypes
import sys
import threading
import time
import uuid
import wave

RATE = 48000
_LOOPBACK, _EVENTS, _CONVERT = 0x00020000, 0x00040000, 0x80000000
_HANDLER = "41D949AB-9862-444A-80F6-C261334DA5EB"
_KNOWN = [uuid.UUID(i).bytes_le for i in ("00000000-0000-0000-C000-000000000046", _HANDLER,
                                          "94EA2B94-E9CC-49E0-C0FF-EE64CA8F5B90")]     # the last: IAgileObject
_AUDIO_CLIENT = uuid.UUID("1CB9AD4C-DBFA-4C32-B178-C2F568A703B2").bytes_le
_CAPTURE_CLIENT = uuid.UUID("C8ADBD64-E71E-48A0-A4DE-185C395CD317").bytes_le


class _Params(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("pid", ctypes.c_uint32), ("mode", ctypes.c_int)]


class _PropVariant(ctypes.Structure):
    _fields_ = [("vt", ctypes.c_uint16), ("_r", ctypes.c_uint16 * 3), ("size", ctypes.c_uint32), ("data", ctypes.c_void_p)]


class _Format(ctypes.Structure):
    _pack_ = 2
    _fields_ = [("tag", ctypes.c_uint16), ("channels", ctypes.c_uint16), ("rate", ctypes.c_uint32),
                ("bytes_per_s", ctypes.c_uint32), ("align", ctypes.c_uint16), ("bits", ctypes.c_uint16),
                ("extra", ctypes.c_uint16)]


def _call(obj, index, *args):
    """Method `index` of a COM object; args are ctypes values."""
    table = ctypes.cast(obj, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
    return ctypes.WINFUNCTYPE(ctypes.c_int32, ctypes.c_void_p, *(type(a) for a in args))(table[index])(obj, *args)


def _check(what, hr):
    if hr < 0:
        raise OSError(f"{what} {hr & 0xFFFFFFFF:08X}")


def _handler(done):
    """The object Windows tells that the sound is ready: (pointer, what must stay alive)."""
    P = ctypes.c_void_p
    query_t = ctypes.WINFUNCTYPE(ctypes.c_int32, P, P, ctypes.POINTER(P))
    count_t = ctypes.WINFUNCTYPE(ctypes.c_uint32, P)
    done_t = ctypes.WINFUNCTYPE(ctypes.c_int32, P, P)

    def query(this, iid, out):
        known = ctypes.string_at(iid, 16) in _KNOWN
        out[0] = this if known else None
        return 0 if known else -2147467262                     # E_NOINTERFACE
    keep = [query_t(query), count_t(lambda _: 2), count_t(lambda _: 1), done_t(lambda _, op: done.set() or 0)]
    table = (P * 4)(*(ctypes.cast(f, P).value for f in keep))
    obj = P(ctypes.addressof(table))
    return ctypes.pointer(obj), (keep, table, obj)


class GameSound:
    _keep = []                                                 # for good: a few hundred bytes for each recording

    def __init__(self, pid, path):
        self.pid, self.path = pid, path
        self.epoch, self.peak, self.error = 0.0, 0, ""
        self._stop, self._ready, self._thread = threading.Event(), threading.Event(), None

    def start(self) -> bool:
        if sys.platform != "win32" or not self.pid:
            self.error = "the game isn't running"
            return False
        self._thread = threading.Thread(target=self._run, daemon=True, name="g6l-sound")
        self._thread.start()
        self._ready.wait(8.0)
        return bool(self.epoch) and not self.error

    def stop(self):
        self._stop.set()
        if self._thread is not None:
            self._thread.join(5.0)

    def _run(self):
        ole = ctypes.WinDLL("ole32")
        ole.CoInitializeEx(None, 0)                            # this thread only; free-threaded, as the API wants
        held = []
        try:
            self._record(held)
        except Exception as error:
            self.error = str(error) or error.__class__.__name__
        finally:
            for obj in reversed(held):
                _call(obj, 2)
            ole.CoUninitialize()
            self._ready.set()

    def _open(self, held, event):
        P = ctypes.c_void_p
        params = _Params(1, self.pid, 0)                       # this process and its children
        var = _PropVariant(vt=65, size=ctypes.sizeof(params), data=ctypes.addressof(params))
        done, op = threading.Event(), P()
        handler, keep = _handler(done)
        self._keep.append((handler, keep, params, var))        # Windows lets go of it only when `op` is released, or later
        activate = ctypes.WinDLL("mmdevapi").ActivateAudioInterfaceAsync
        activate.restype = ctypes.c_int32
        activate.argtypes = [ctypes.c_wchar_p, ctypes.c_char_p, P, P, ctypes.POINTER(P)]
        _check("sound", activate("VAD\\Process_Loopback", _AUDIO_CLIENT, ctypes.addressof(var), handler, ctypes.byref(op)))
        if not done.wait(5.0):
            raise OSError("sound: no answer")
        held.append(op)
        result, client = ctypes.c_int32(), P()
        _check("sound", _call(op, 3, ctypes.pointer(result), ctypes.pointer(client)))
        _check("sound", result.value)
        held.append(client)
        fmt = _Format(1, 2, RATE, RATE * 4, 4, 16, 0)
        _check("sound format", _call(client, 3, ctypes.c_int(0), ctypes.c_uint32(_LOOPBACK | _EVENTS | _CONVERT),
                                     ctypes.c_int64(2_000_000), ctypes.c_int64(0), ctypes.pointer(fmt), P()))
        _check("sound event", _call(client, 13, P(event)))
        capture, iid = P(), ctypes.create_string_buffer(_CAPTURE_CLIENT, 16)
        _check("sound capture", _call(client, 14, ctypes.pointer(iid), ctypes.pointer(capture)))
        held.append(capture)
        return client, capture

    def _record(self, held):
        k32 = ctypes.WinDLL("kernel32")
        k32.CreateEventW.restype = ctypes.c_void_p
        k32.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        k32.CloseHandle.argtypes = [ctypes.c_void_p]
        event = k32.CreateEventW(None, False, False, None)
        try:
            client, capture = self._open(held, event)
            with wave.open(str(self.path), "wb") as out:
                out.setnchannels(2)
                out.setsampwidth(2)
                out.setframerate(RATE)
                _check("sound start", _call(client, 10))
                track = Track(out, time.perf_counter())
                self.epoch = track.epoch
                self._ready.set()
                while not self._stop.is_set():
                    k32.WaitForSingleObject(event, 100)
                    self._take(capture, track)
                self.peak = track.peak
                _call(client, 11)
        finally:
            k32.CloseHandle(event)

    @staticmethod
    def _take(capture, track):
        n = ctypes.c_uint32()
        while _call(capture, 5, ctypes.pointer(n)) == 0 and n.value:
            data, frames, flags = ctypes.c_void_p(), ctypes.c_uint32(), ctypes.c_uint32()
            pos, qpc = ctypes.c_uint64(), ctypes.c_uint64()
            _check("sound", _call(capture, 3, ctypes.pointer(data), ctypes.pointer(frames), ctypes.pointer(flags),
                                  ctypes.pointer(pos), ctypes.pointer(qpc)))
            count = frames.value
            pcm = bytes(count * 4) if flags.value & 2 or not data.value else ctypes.string_at(data, count * 4)
            now = time.perf_counter()
            at = qpc.value / 1e7                               # the same clock as perf_counter
            track.add(pcm, at if abs(now - at) < 1.0 else now - count / RATE)
            _call(capture, 4, frames)


class Track:
    """Puts blocks of sound where they belong in time: a program that plays
    nothing sends nothing, so gaps are filled with silence."""
    SLACK = 0.02                                               # s

    def __init__(self, out, epoch):
        self.out, self.epoch, self.frames, self.peak = out, epoch, 0, 0

    def add(self, pcm, at):
        gap = round((at - self.epoch) * RATE) - self.frames
        if gap > self.SLACK * RATE:
            self.out.writeframes(bytes(gap * 4))
            self.frames += gap
        samples = array.array("h", pcm)
        if samples:
            self.peak = max(self.peak, max(samples), -min(samples))
        self.out.writeframes(pcm)
        self.frames += len(pcm) // 4
