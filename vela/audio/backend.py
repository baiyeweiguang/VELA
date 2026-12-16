"""Optional native audio renderer and inverse FFT."""

try:
    import _vela_nativeaudio as module
except ImportError:
    module = None

inverse = getattr(module, "inverse", None)
