"""PCM buffers, audio options and the event data shared by sampling and mixing."""

from __future__ import annotations

from array import array
from dataclasses import dataclass

TRACK_COUNT = 256


@dataclass(frozen=True)
class AudioOptions:
    sample_rate: int = 48_000
    channels: int = 2
    clip: str = "error"
    tracks: tuple[int, ...] = ()  # Empty selects the full mix.

    def __post_init__(self):
        if type(self.sample_rate) is not int or self.sample_rate not in (44_100, 48_000):
            raise ValueError("sample_rate must be 44100 or 48000")
        if type(self.channels) is not int or self.channels != 2:
            raise ValueError("channels must be 2")
        if self.clip not in ("error", "hard"):
            raise ValueError("clip must be error or hard")
        if not isinstance(self.tracks, (tuple, list)) or any(
            type(t) is not int or not 0 <= t < TRACK_COUNT for t in self.tracks
        ):
            raise ValueError(f"tracks must be a sequence of integers from 0 to {TRACK_COUNT - 1}")
        object.__setattr__(self, "tracks", tuple(sorted(set(self.tracks))))


@dataclass(frozen=True)
class AudioBuffer:
    """Read-only interleaved little-endian float32 mix, starting at scene time zero."""

    sample_rate: int
    channels: int
    frames: int
    pcm: bytes

    def __post_init__(self):
        AudioOptions(self.sample_rate, self.channels)
        if type(self.frames) is not int or self.frames < 0:
            raise ValueError("frames must be a nonnegative integer")
        if not isinstance(self.pcm, bytes) or len(self.pcm) != self.frames * self.channels * 4:
            raise ValueError("PCM must contain float32 bytes matching the frame and channel counts")


@dataclass(frozen=True)
class AudioEvent:
    index: int
    at: int
    track: int
    start: int
    frames: int
    channels: int | None
    pcm: array | None
    calls: tuple
