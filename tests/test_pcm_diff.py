"""The audio verdict covers exported samples independently of the SVG."""

import hashlib
import json
import struct
import unittest
import wave
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import compile_media, export_wav
from vela.tools.pcm_diff import compare_audio


def write(path, samples, channels=2, width=2, rate=48000):
    with wave.open(str(path), "wb") as wav:
        wav.setparams((channels, width, rate, 0, "NONE", ""))
        wav.writeframes(samples)


class PcmDiffTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.left = Path(folder.name, "old.wav")
        self.right = Path(folder.name, "new.wav")

    def compare(self, status, equal, frame=None):
        result = compare_audio(self.left, self.right)
        json.dumps(result, allow_nan=False)
        self.assertEqual(result["status"], status)
        self.assertIs(result["equal"], equal)
        self.assertEqual(result["first_different_frame"], frame)
        return result

    def test_ignores_metadata_on_both_sides_of_pcm(self):
        export_wav(compile_media('vela! 0.5;import {pcm} from "std:audio";svg! { sound! $(pcm(1ms,s=>[.5,-.5],2)); }'), self.left)
        wav = self.left.read_bytes()
        junk = b"JUNK\x03\0\0\0abc\0"
        body = wav[8:36] + junk + wav[36:] + junk
        self.right.write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)
        result = self.compare("equal", True)
        for side in (result["left"], result["right"]):
            self.assertEqual(side["status"], "ok")
            self.assertEqual(side["pcm_sha256"], hashlib.sha256(wav[44:]).hexdigest())
            self.assertEqual(side["frames"], 48)
            self.assertEqual(side["sample_rate"], 48000)
            self.assertEqual(side["channels"], 2)
            self.assertEqual(side["bits_per_sample"], 16)

    def test_changes_in_right_channel_and_length(self):
        prefix = bytes(4 * 16385)
        write(self.left, prefix + bytes(4))
        write(self.right, prefix + b"\0\0\0\x01")
        result = self.compare("different", False, 16385)
        self.assertNotEqual(result["left"]["pcm_sha256"], result["right"]["pcm_sha256"])
        write(self.right, prefix)
        self.compare("different", False, 16385)
        write(self.right, bytes(65536))
        self.compare("different", False, 16384)
        write(self.right, b"")
        self.compare("different", False, 0)
        write(self.left, b"")
        self.compare("equal", True)

    def test_format_is_part_of_equality(self):
        write(self.left, bytes(12))
        for options in (dict(rate=44100), dict(channels=1), dict(width=3)):
            with self.subTest(options=options):
                write(self.right, bytes(12), **options)
                self.compare("different", False)

    def test_optional_sidecars(self):
        self.compare("absent", None)
        write(self.right, bytes(4))
        result = self.compare("missing", False)
        self.assertEqual(result["left"]["status"], "absent")
        self.assertEqual(result["right"]["frames"], 1)

    def test_invalid_or_unsupported_wav_does_not_claim_equality(self):
        write(self.left, bytes(4))
        wav = self.left.read_bytes()
        for data in (
            b"", b"invalid wav header", wav[:-1], wav[:20] + b"\x03" + wav[21:],
            wav[:32] + b"\x02" + wav[33:], wav[:40] + struct.pack("<I", 3) + wav[44:],
        ):
            with self.subTest(data=data):
                self.right.write_bytes(data)
                result = self.compare("error", None)
                self.assertTrue(result["right"]["error"])
                self.assertEqual(result["left"]["status"], "ok")
