#!/usr/bin/env python3
"""External clipboard/display helper for the inputplatform probe (Linux X11 and macOS NSPasteboard)."""
import ctypes
import ctypes.util
import os
import subprocess
import sys


def _macos_runtime():
    objc = ctypes.cdll.LoadLibrary(ctypes.util.find_library('objc'))
    appkit = ctypes.cdll.LoadLibrary('/System/Library/Frameworks/AppKit.framework/AppKit')
    ctypes.cdll.LoadLibrary('/System/Library/Frameworks/Foundation.framework/Foundation')
    objc.objc_getClass.restype = ctypes.c_void_p
    objc.objc_getClass.argtypes = [ctypes.c_char_p]
    objc.sel_registerName.restype = ctypes.c_void_p
    objc.sel_registerName.argtypes = [ctypes.c_char_p]
    send_addr = ctypes.cast(objc.objc_msgSend, ctypes.c_void_p).value

    def msg(obj, sel_name, restype=ctypes.c_void_p, argtypes=(), *args):
        fn = ctypes.CFUNCTYPE(restype, ctypes.c_void_p, ctypes.c_void_p, *argtypes)(send_addr)
        return fn(obj, objc.sel_registerName(sel_name), *args)

    return objc, appkit, msg


def _macos_nsstr(objc, msg, data: bytes):
    ns_string = objc.objc_getClass(b'NSString')
    alloc = msg(ns_string, b'alloc')
    return msg(alloc, b'initWithBytes:length:encoding:', ctypes.c_void_p,
               (ctypes.c_char_p, ctypes.c_ulong, ctypes.c_ulong), data, len(data), 4)


def _macos_from_nsstr(msg, obj):
    if not obj:
        return None
    length = msg(obj, b'lengthOfBytesUsingEncoding:', ctypes.c_ulong, (ctypes.c_ulong,), 4)
    if length == 0:
        return b''
    ptr = msg(obj, b'cStringUsingEncoding:', ctypes.c_void_p, (ctypes.c_ulong,), 4)
    if not ptr:
        return None
    return ctypes.string_at(ptr, length)


def get_macos_clipboard_change_count():
    """Return NSPasteboard.generalPasteboard.changeCount as an integer."""
    objc, _, msg = _macos_runtime()
    pb = msg(objc.objc_getClass(b'NSPasteboard'), b'generalPasteboard')
    return int(msg(pb, b'changeCount', ctypes.c_long))


def save_macos_clipboard():
    """Snapshot all items and type representations on NSPasteboard.generalPasteboard."""
    objc, _, msg = _macos_runtime()
    pb = msg(objc.objc_getClass(b'NSPasteboard'), b'generalPasteboard')
    items = msg(pb, b'pasteboardItems')
    saved = []
    if items:
        count = msg(items, b'count', ctypes.c_ulong)
        for i in range(count):
            item = msg(items, b'objectAtIndex:', ctypes.c_void_p, (ctypes.c_ulong,), i)
            types = msg(item, b'types')
            tcount = msg(types, b'count', ctypes.c_ulong) if types else 0
            entries = []
            for j in range(tcount):
                t = msg(types, b'objectAtIndex:', ctypes.c_void_p, (ctypes.c_ulong,), j)
                tname = _macos_from_nsstr(msg, t)
                data = msg(item, b'dataForType:', ctypes.c_void_p, (ctypes.c_void_p,), t)
                if tname is not None and data:
                    dlen = msg(data, b'length', ctypes.c_ulong)
                    dptr = msg(data, b'bytes', ctypes.c_void_p)
                    raw = ctypes.string_at(dptr, dlen) if dlen and dptr else b''
                    entries.append((tname, raw))
            if entries:
                saved.append(entries)
    return saved


def restore_macos_clipboard(saved):
    """Restore a snapshot produced by save_macos_clipboard()."""
    objc, _, msg = _macos_runtime()
    pb = msg(objc.objc_getClass(b'NSPasteboard'), b'generalPasteboard')
    ns_data = objc.objc_getClass(b'NSData')
    ns_item = objc.objc_getClass(b'NSPasteboardItem')
    ns_marray = objc.objc_getClass(b'NSMutableArray')
    msg(pb, b'clearContents', ctypes.c_long)
    if not saved:
        return
    arr = msg(ns_marray, b'array')
    for entries in saved:
        item = msg(msg(ns_item, b'alloc'), b'init')
        for tname, raw in entries:
            t = _macos_nsstr(objc, msg, tname)
            data = msg(ns_data, b'dataWithBytes:length:', ctypes.c_void_p,
                       (ctypes.c_char_p, ctypes.c_ulong), raw, len(raw))
            msg(item, b'setData:forType:', ctypes.c_bool, (ctypes.c_void_p, ctypes.c_void_p), data, t)
            msg(t, b'release', None)
        msg(arr, b'addObject:', None, (ctypes.c_void_p,), item)
        msg(item, b'release', None)
    msg(pb, b'writeObjects:', ctypes.c_bool, (ctypes.c_void_p,), arr)


def _record_macos_change_count(msg, pb):
    path = os.environ.get('INPUTPLATFORM_CHANGE_COUNT_FILE')
    if path:
        count = int(msg(pb, b'changeCount', ctypes.c_long))
        with open(path, 'w', encoding='utf-8') as f:
            f.write(f'{count}\n')


def restore_macos_clipboard_if_unchanged(saved, expected_change_count):
    """Restore `saved` only when NSPasteboard.changeCount still equals `expected_change_count`.

    Checks `changeCount` immediately before `clearContents` inside one runtime call to keep the
    window as narrow as AppKit allows. Returns True if restored, False if a newer external copy
    was detected and preserved.
    """
    objc, _, msg = _macos_runtime()
    pb = msg(objc.objc_getClass(b'NSPasteboard'), b'generalPasteboard')
    current = msg(pb, b'changeCount', ctypes.c_long)
    if expected_change_count is None or current != expected_change_count:
        return False
    ns_data = objc.objc_getClass(b'NSData')
    ns_item = objc.objc_getClass(b'NSPasteboardItem')
    ns_marray = objc.objc_getClass(b'NSMutableArray')
    msg(pb, b'clearContents', ctypes.c_long)
    if not saved:
        return True
    arr = msg(ns_marray, b'array')
    for entries in saved:
        item = msg(msg(ns_item, b'alloc'), b'init')
        for tname, raw in entries:
            t = _macos_nsstr(objc, msg, tname)
            data = msg(ns_data, b'dataWithBytes:length:', ctypes.c_void_p,
                       (ctypes.c_char_p, ctypes.c_ulong), raw, len(raw))
            msg(item, b'setData:forType:', ctypes.c_bool, (ctypes.c_void_p, ctypes.c_void_p), data, t)
            msg(t, b'release', None)
        msg(arr, b'addObject:', None, (ctypes.c_void_p,), item)
        msg(item, b'release', None)
    msg(pb, b'writeObjects:', ctypes.c_bool, (ctypes.c_void_p,), arr)
    return True


def _run_macos(mode):
    objc, appkit, msg = _macos_runtime()
    pb = msg(objc.objc_getClass(b'NSPasteboard'), b'generalPasteboard')
    str_type = ctypes.c_void_p.in_dll(appkit, 'NSPasteboardTypeString').value
    png_type = ctypes.c_void_p.in_dll(appkit, 'NSPasteboardTypePNG').value
    if mode == 'get':
        obj = msg(pb, b'stringForType:', ctypes.c_void_p, (ctypes.c_void_p,), str_type)
        data = _macos_from_nsstr(msg, obj)
        if data is not None:
            sys.stdout.buffer.write(data)
    elif mode == 'mark':
        _record_change_count(msg(pb, b'changeCount', ctypes.c_long))
    elif mode == 'clear':
        msg(pb, b'clearContents', ctypes.c_long)
        _record_macos_change_count(msg, pb)
    elif mode == 'nontext':
        msg(pb, b'clearContents', ctypes.c_long)
        raw = b'\x89PNG\r\n\x1a\n'
        ns_data = objc.objc_getClass(b'NSData')
        data = msg(ns_data, b'dataWithBytes:length:', ctypes.c_void_p,
                   (ctypes.c_char_p, ctypes.c_ulong), raw, len(raw))
        if not msg(pb, b'setData:forType:', ctypes.c_bool, (ctypes.c_void_p, ctypes.c_void_p), data, png_type):
            raise RuntimeError('NSPasteboard setData:forType: failed for PNG')
        _record_macos_change_count(msg, pb)
    elif mode == 'set':
        value = sys.stdin.buffer.read()
        msg(pb, b'clearContents', ctypes.c_long)
        text = _macos_nsstr(objc, msg, value)
        try:
            if not msg(pb, b'setString:forType:', ctypes.c_bool, (ctypes.c_void_p, ctypes.c_void_p), text, str_type):
                raise RuntimeError('NSPasteboard setString:forType: failed')
        finally:
            msg(text, b'release', None)
        _record_macos_change_count(msg, pb)
    else:
        raise SystemExit(f'unsupported macOS clipboard_control mode: {mode}')


def _run_linux(mode):
    if mode == 'workarea':
        subprocess.run(['xprop', '-root', '-f', '_NET_WORKAREA', '32c', '-set', '_NET_WORKAREA', '0, 40, 1280, 640'], check=True, stdout=subprocess.DEVNULL)
    elif mode == 'workarea-clear':
        subprocess.run(['xprop', '-root', '-remove', '_NET_WORKAREA'], check=True, stdout=subprocess.DEVNULL)
    elif mode == 'focus':
        pid = int(sys.stdin.read())
        windows = subprocess.check_output(['xdotool', 'search', '--pid', str(pid)], text=True).split()
        subprocess.run(['xdotool', 'windowfocus', '--sync', windows[-1]], check=True)
    elif mode == 'display':
        sys.stdout.write(subprocess.check_output(['xrandr', '--verbose'], text=True))
    elif mode == 'get':
        result = subprocess.run(['xclip', '-selection', 'clipboard', '-o'], capture_output=True, timeout=8)
        if result.returncode == 0:
            sys.stdout.buffer.write(result.stdout)
    elif mode == 'clear':
        subprocess.run(['xclip', '-selection', 'clipboard', '-i'], input=b'', stdout=subprocess.DEVNULL, check=True)
    else:
        target = 'image/png' if mode == 'nontext' else 'UTF8_STRING'
        value = b'not text' if mode == 'nontext' else sys.stdin.buffer.read()
        subprocess.run(['xclip', '-selection', 'clipboard', '-target', target, '-i'], input=value,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)


if __name__ == '__main__':
    mode = sys.argv[1]
    if sys.platform == 'darwin':
        _run_macos(mode)
    else:
        _run_linux(mode)
