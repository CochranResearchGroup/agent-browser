#!/usr/bin/python3
"""Observe one synthetic pixel on the paired fixture's X11 root window."""
import ctypes as c
import importlib.util
import json
import os
import sys
import time

x = c.CDLL('libX11.so.6')


def bind(name, result, *args):
    fn = getattr(x, name)
    fn.restype = result
    fn.argtypes = args
    return fn


open_display = bind('XOpenDisplay', c.c_void_p, c.c_char_p)
root_window = bind('XDefaultRootWindow', c.c_ulong, c.c_void_p)
get_image = bind('XGetImage', c.c_void_p, c.c_void_p, c.c_ulong, c.c_int, c.c_int,
                 c.c_uint, c.c_uint, c.c_ulong, c.c_int)
get_pixel = bind('XGetPixel', c.c_ulong, c.c_void_p, c.c_int, c.c_int)
destroy = bind('XDestroyImage', c.c_int, c.c_void_p)
close = bind('XCloseDisplay', c.c_int, c.c_void_p)

if __name__ == '__main__':
    cx, cy = map(int, sys.argv[1:3])
    stable = None
    if '--stable-after' in sys.argv:
        spec = importlib.util.spec_from_file_location(
            'fixture_stable_time', os.environ['AGENT_BROWSER_SMOKE_TIME_OBSERVER'])
        service = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(service)
        stable = service.observation
    timeout = int(sys.argv[3]) / 1000 if len(sys.argv) > 3 and sys.argv[3].isdigit() else 5
    display = open_display(os.environ['DISPLAY'].encode())
    assert display, 'Could not open the dedicated fixture display'
    window = root_window(display)
    try:
        for line in sys.stdin:
            expected = tuple(map(int, line.split()))
            armed = False
            last_different_request = None
            until = time.monotonic() + timeout
            while time.monotonic() < until:
                requested = time.monotonic_ns()
                image = get_image(display, window, cx, cy, 1, 1, -1, 2)
                assert image, 'Could not capture the synthetic X11 pixel'
                pixel = get_pixel(image, 0, 0)
                destroy(image)
                rgb = tuple((pixel >> shift) & 255 for shift in (16, 8, 0))
                matches = all(abs(a - b) < 8 for a, b in zip(rgb, expected))
                if not matches:
                    last_different_request = requested
                if not armed and not matches:
                    print(json.dumps({'phase': 'armed'}), flush=True)
                    armed = True
                elif armed and matches:
                    observed = time.monotonic_ns()
                    try:
                        observation = stable() if stable else None
                    except Exception as error:
                        print(json.dumps({'error': 'X11 pixel matched but the StableTime '
                                                   f'observation failed: {type(error).__name__}'}),
                              flush=True)
                        break
                    print(json.dumps({'phase': 'matched', 'atNs': str(observed),
                                      'lastDifferentAtNs': str(last_different_request),
                                      'qualifiedAtNs': str(time.monotonic_ns()),
                                      'stable': observation}), flush=True)
                    break
                time.sleep(.004)
            else:
                reason = ('before input' if not armed else 'after input')
                print(json.dumps({'error': f'Expected color {expected} transition {reason} '
                                           f'within {timeout}s; last pixel {rgb}'}), flush=True)
                break
    finally:
        close(display)
