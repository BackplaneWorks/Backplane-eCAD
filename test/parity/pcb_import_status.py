"""Shared classification for the native side of PCB import comparisons."""


def deferred(code, messages):
    """Recognize both the unavailable bridge and an explicitly disabled bridge.

    >>> deferred(127, '') and deferred(254, '')
    True
    >>> deferred(2, 'error: pcb import: unsupported command or options\\n')
    True
    >>> deferred(2, 'error: pcb import: cannot write output')
    False
    >>> deferred(3, 'error: pcb import: unsupported command or options')
    False
    """
    if code in (127, 254):
        return True
    # NO_BRIDGE takes precedence over the scripts' /nonexistent bridge.
    last_line = messages.rstrip().rpartition('\n')[2]
    return code == 2 and last_line == 'error: pcb import: unsupported command or options'
