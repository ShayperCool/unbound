#!/usr/bin/env python3
"""Carbon TIS keyboard input-source helper for the macOS IME probe.

Supports snapshotting the active macOS input source (and whether Japanese Romaji IME was
already enabled), selecting a requested input source by ID, and restoring the exact prior state.
"""
import ctypes
from ctypes import c_bool, c_int32, c_long, c_uint32, c_void_p
import json
import sys
import time

PARENT_JP_ID = 'com.apple.inputmethod.Kotoeri.RomajiTyping'
JP_ID = 'com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese'
ABC_ID = 'com.apple.keylayout.ABC'

_CARBON = None
_CF = None


def _libs():
    global _CARBON, _CF
    if _CARBON is None:
        _CARBON = ctypes.CDLL('/System/Library/Frameworks/Carbon.framework/Carbon')
        _CF = ctypes.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')

        _CARBON.TISCreateInputSourceList.argtypes = [c_void_p, c_bool]
        _CARBON.TISCreateInputSourceList.restype = c_void_p
        _CARBON.TISCopyCurrentKeyboardInputSource.argtypes = []
        _CARBON.TISCopyCurrentKeyboardInputSource.restype = c_void_p
        _CARBON.TISGetInputSourceProperty.argtypes = [c_void_p, c_void_p]
        _CARBON.TISGetInputSourceProperty.restype = c_void_p
        _CARBON.TISSelectInputSource.argtypes = [c_void_p]
        _CARBON.TISSelectInputSource.restype = c_int32
        _CARBON.TISEnableInputSource.argtypes = [c_void_p]
        _CARBON.TISEnableInputSource.restype = c_int32
        _CARBON.TISDisableInputSource.argtypes = [c_void_p]
        _CARBON.TISDisableInputSource.restype = c_int32

        _CF.CFArrayGetCount.argtypes = [c_void_p]
        _CF.CFArrayGetCount.restype = c_long
        _CF.CFArrayGetValueAtIndex.argtypes = [c_void_p, c_long]
        _CF.CFArrayGetValueAtIndex.restype = c_void_p
        _CF.CFStringGetCString.argtypes = [c_void_p, ctypes.c_char_p, c_long, c_uint32]
        _CF.CFStringGetCString.restype = c_bool
        _CF.CFBooleanGetValue.argtypes = [c_void_p]
        _CF.CFBooleanGetValue.restype = c_bool
        _CF.CFRetain.argtypes = [c_void_p]
        _CF.CFRetain.restype = c_void_p
        _CF.CFRelease.argtypes = [c_void_p]
    return _CARBON, _CF


def _cfstr(ref):
    _, cf = _libs()
    if not ref:
        return None
    buf = ctypes.create_string_buffer(512)
    if cf.CFStringGetCString(ref, buf, 512, 0x08000100):
        return buf.value.decode('utf-8', 'replace')
    return None


def _find_source(target_id):
    carbon, cf = _libs()
    k_id = c_void_p.in_dll(carbon, 'kTISPropertyInputSourceID')
    k_en = c_void_p.in_dll(carbon, 'kTISPropertyInputSourceIsEnabled')
    arr = carbon.TISCreateInputSourceList(None, True)
    if not arr:
        return None, False
    try:
        n = cf.CFArrayGetCount(arr)
        for i in range(n):
            src = cf.CFArrayGetValueAtIndex(arr, i)
            if _cfstr(carbon.TISGetInputSourceProperty(src, k_id)) == target_id:
                en_ref = carbon.TISGetInputSourceProperty(src, k_en)
                enabled = bool(cf.CFBooleanGetValue(en_ref)) if en_ref else False
                cf.CFRetain(src)
                return src, enabled
    finally:
        cf.CFRelease(arr)
    return None, False


def snapshot_state():
    """Returns the current macOS keyboard input source ID and whether Japanese IME was enabled."""
    carbon, cf = _libs()
    k_id = c_void_p.in_dll(carbon, 'kTISPropertyInputSourceID')
    cur = carbon.TISCopyCurrentKeyboardInputSource()
    try:
        cur_id = _cfstr(carbon.TISGetInputSourceProperty(cur, k_id)) if cur else ABC_ID
    finally:
        if cur:
            cf.CFRelease(cur)
    parent, parent_enabled = _find_source(PARENT_JP_ID)
    if parent:
        cf.CFRelease(parent)
    jp, jp_enabled = _find_source(JP_ID)
    if jp:
        cf.CFRelease(jp)
    return {
        'current_id': cur_id or ABC_ID,
        'parent_jp_enabled': parent_enabled,
        'jp_enabled': jp_enabled,
    }


def select_source(target_id):
    """Enables (if needed) and selects the requested macOS input source by ID."""
    carbon, cf = _libs()
    if target_id.startswith(PARENT_JP_ID + '.'):
        parent, _ = _find_source(PARENT_JP_ID)
        if parent:
            try:
                carbon.TISEnableInputSource(parent)
            finally:
                cf.CFRelease(parent)
    src, _ = _find_source(target_id)
    if not src:
        raise RuntimeError(f'macOS input source not found: {target_id}')
    try:
        carbon.TISEnableInputSource(src)
        err = carbon.TISSelectInputSource(src)
        if err != 0:
            raise RuntimeError(f'TISSelectInputSource({target_id}) failed with OSStatus {err}')
    finally:
        cf.CFRelease(src)
    time.sleep(0.05)


def restore_state(state):
    """Restores the snapshotted macOS input source and disables Japanese IME if we enabled it."""
    if not state:
        return
    carbon, cf = _libs()
    orig_id = state.get('current_id') or ABC_ID
    src, _ = _find_source(orig_id)
    if src:
        try:
            carbon.TISEnableInputSource(src)
            carbon.TISSelectInputSource(src)
        finally:
            cf.CFRelease(src)
    if not state.get('jp_enabled', False):
        jp, _ = _find_source(JP_ID)
        if jp:
            try:
                carbon.TISDisableInputSource(jp)
            finally:
                cf.CFRelease(jp)
    if not state.get('parent_jp_enabled', False):
        parent, _ = _find_source(PARENT_JP_ID)
        if parent:
            try:
                carbon.TISDisableInputSource(parent)
            finally:
                cf.CFRelease(parent)
    time.sleep(0.05)


def main():
    if len(sys.argv) < 2:
        raise SystemExit('usage: ime_control.py <snapshot|select ID|restore JSON>')
    cmd = sys.argv[1]
    if cmd == 'snapshot':
        print(json.dumps(snapshot_state()))
        return 0
    if cmd == 'select':
        if len(sys.argv) != 3:
            raise SystemExit('usage: ime_control.py select <input-source-id>')
        select_source(sys.argv[2])
        return 0
    if cmd == 'restore':
        if len(sys.argv) != 3:
            raise SystemExit('usage: ime_control.py restore <json>')
        restore_state(json.loads(sys.argv[2]))
        return 0
    raise SystemExit(f'unknown command: {cmd}')


if __name__ == '__main__':
    sys.exit(main())
