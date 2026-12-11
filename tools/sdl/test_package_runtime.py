"""Check runtime metadata and preserve the complete pinned GameInput MIT notice."""
import hashlib
import io
import importlib.util
import json
import struct
import tempfile
import unittest
from unittest.mock import patch
import urllib.error
from pathlib import Path


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


runtime = load('runtime', 'package-runtime.py')
builder = load('builder', 'build-sdl.py')

# Only the public license notice is reproduced; no SDK declarations or runtime.
GAMEINPUT_NOTICE = (
    b'// Copyright (c) Microsoft Corporation.\r\n'
    b'//\r\n'
    b'// This file is licensed under the MIT License.\r\n'
    b'//\r\n'
    b'// Permission is hereby granted, free of charge, to any person obtaining a copy \r\n'
    b'// of this software and associated documentation files (the "Software"), to deal \r\n'
    b'// in the Software without restriction, including without limitation the rights \r\n'
    b'// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell \r\n'
    b'// copies of the Software, and to permit persons to whom the Software is \r\n'
    b'// furnished to do so, subject to the following conditions: \r\n'
    b'//\r\n'
    b'// The above copyright notice and this permission notice shall be included in all \r\n'
    b'// copies or substantial portions of the Software. \r\n'
    b'//\r\n'
    b'// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR \r\n'
    b'// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, \r\n'
    b'// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE \r\n'
    b'// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER \r\n'
    b'// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, \r\n'
    b'// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE \r\n'
    b'// SOFTWARE.\r\n'
    b'\r\n'
)


class Packaging(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.src = root / 'sdl'
        self.src.mkdir()
        self.dest = root / 'bin'
        dll = bytearray(160)
        dll[:2] = b'MZ'
        struct.pack_into('<I', dll, 60, 64)
        dll[64:68] = b'PE\0\0'
        struct.pack_into('<H', dll, 68, 0x8664)
        dll += b'LARP_SDL_GameInputSDKVersion\0'
        self.dll = dll
        (self.src / 'SDL3.dll').write_bytes(dll)
        (self.src / 'SDL-LICENSE.txt').write_text('SDL license fixture')
        (self.src / 'GameInput-header-LICENSE.txt').write_bytes(GAMEINPUT_NOTICE)
        self.valid = {
            'format': 1,
            'sdl_version': 'fixture',
            'target': 'x86_64-pc-windows-msvc',
            'gameinput_sdk_api': 3,
            'features': ['GameInput', 'WGI', 'HIDAPI'],
            'dll_sha256': hashlib.sha256(dll).hexdigest(),
            'gameinput_header_license_sha256': hashlib.sha256(GAMEINPUT_NOTICE).hexdigest(),
        }
        self.write_manifest(self.valid)

    def write_manifest(self, manifest):
        (self.src / 'SDL3-build.json').write_text(json.dumps(manifest))

    def test_rejects_changed_dll_missing_sdk_or_backends_and_existing_destination(self):
        for change in [
            {'dll_sha256': 'wrong'},
            {'gameinput_sdk_api': 0},
            {'features': ['GameInput']},
            {'target': 'x86'},
            {'gameinput_header_license_sha256': 'wrong'},
        ]:
            with self.subTest(change=change):
                self.write_manifest(self.valid | change)
                with self.assertRaises(ValueError):
                    runtime.copy_runtime(self.src, self.dest)
                self.assertFalse(self.dest.exists())
        self.write_manifest(self.valid)
        runtime.copy_runtime(self.src, self.dest)
        self.assertEqual((self.dest / 'SDL3.dll').read_bytes(), self.dll)
        with self.assertRaises(ValueError):
            runtime.copy_runtime(self.src, self.dest)

    def test_packages_the_complete_header_notice_byte_for_byte(self):
        self.assertEqual(builder.GAMEINPUT_HEADER_LICENSE_SHA256,
                         hashlib.sha256(GAMEINPUT_NOTICE).hexdigest())
        self.assertEqual(runtime.GAMEINPUT_HEADER_LICENSE_SHA256,
                         builder.GAMEINPUT_HEADER_LICENSE_SHA256)
        header = GAMEINPUT_NOTICE + b'#pragma once\r\n// SDK declarations omitted\r\n'
        notice = builder.gameinput_header_license(header)
        (self.src / 'GameInput-header-LICENSE.txt').write_bytes(notice)
        runtime.copy_runtime(self.src, self.dest)
        shipped = (self.dest / 'GameInput-header-LICENSE.txt').read_bytes()
        self.assertEqual(shipped, GAMEINPUT_NOTICE)
        self.assertIn(b'Copyright (c) Microsoft Corporation.', shipped)
        self.assertIn(b'Permission is hereby granted, free of charge', shipped)
        self.assertIn(b'The above copyright notice and this permission notice', shipped)
        self.assertIn(b'THE SOFTWARE IS PROVIDED "AS IS"', shipped)
        self.assertTrue(shipped.rstrip().endswith(b'// SOFTWARE.'))
        self.assertNotIn(b'#pragma', shipped)

    def test_extracts_the_notice_independently_of_the_header_guard(self):
        header = GAMEINPUT_NOTICE + b'#ifndef GAMEINPUT_H\r\n#define GAMEINPUT_H\r\n'
        self.assertEqual(builder.gameinput_header_license(header), GAMEINPUT_NOTICE)

    def test_builder_rejects_missing_or_truncated_header_notices(self):
        for notice in [b'', GAMEINPUT_NOTICE.split(b'// THE SOFTWARE')[0],
                       GAMEINPUT_NOTICE.replace(b'// SOFTWARE.', b'// removed')]:
            with self.subTest(notice=notice):
                with self.assertRaisesRegex(RuntimeError, 'complete MIT license'):
                    builder.gameinput_header_license(notice + b'#pragma once\r\n')

    def test_rejects_missing_truncated_or_wrong_license_before_copying(self):
        notice = self.src / 'GameInput-header-LICENSE.txt'
        for data in [None, b'', GAMEINPUT_NOTICE.split(b'// THE SOFTWARE')[0],
                     b'MICROSOFT SOFTWARE LICENSE TERMS\r\n']:
            with self.subTest(data=data):
                if data is None:
                    notice.unlink()
                else:
                    notice.write_bytes(data)
                    # A manifest cannot bless a matching hash of incomplete text.
                    self.write_manifest(self.valid | {
                        'gameinput_header_license_sha256': hashlib.sha256(data).hexdigest(),
                    })
                with self.assertRaisesRegex(ValueError, 'license|LICENSE'):
                    runtime.copy_runtime(self.src, self.dest)
                self.assertFalse(self.dest.exists())

    def test_accepts_older_manifest_only_with_the_verified_complete_notice(self):
        old = dict(self.valid)
        del old['gameinput_header_license_sha256']
        self.write_manifest(old)
        runtime.copy_runtime(self.src, self.dest)
        self.assertEqual((self.dest / 'GameInput-header-LICENSE.txt').read_bytes(),
                         GAMEINPUT_NOTICE)


class AssetCache(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.data = b'pinned source fixture'
        self.digest = hashlib.sha256(self.data).hexdigest()

    def test_verified_cache_never_uses_the_network(self):
        (self.work / 'source.tar.gz').write_bytes(self.data)
        with patch.object(builder.urllib.request, 'urlopen', side_effect=AssertionError('network')):
            for offline in (False, True):
                self.assertEqual(builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, offline), self.work / 'source.tar.gz')

    def test_offline_missing_cache_is_actionable_and_never_downloads(self):
        with patch.object(builder.urllib.request, 'urlopen', side_effect=AssertionError('network')):
            with self.assertRaisesRegex(RuntimeError, 'preseed.*source.tar.gz'):
                builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, True)

    def test_download_failure_leaves_no_cache_and_explains_recovery(self):
        with patch.object(builder.urllib.request, 'urlopen', side_effect=urllib.error.URLError('unavailable')):
            with self.assertRaisesRegex(RuntimeError, 'preseed.*source.tar.gz'):
                builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, False)
        self.assertEqual(list(self.work.iterdir()), [])

    def test_successful_download_is_verified_before_it_enters_cache(self):
        with patch.object(builder.urllib.request, 'urlopen', return_value=io.BytesIO(self.data)):
            result = builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, False)
        self.assertEqual(result.read_bytes(), self.data)
        self.assertEqual(list(self.work.iterdir()), [result])

    def test_bad_download_leaves_no_cache_or_partial_file(self):
        with patch.object(builder.urllib.request, 'urlopen', return_value=io.BytesIO(b'wrong')):
            with self.assertRaisesRegex(RuntimeError, 'Checksum mismatch'):
                builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, False)
        self.assertEqual(list(self.work.iterdir()), [])

    def test_bad_cache_is_rejected_without_network_fallback(self):
        (self.work / 'source.tar.gz').write_bytes(b'wrong')
        with patch.object(builder.urllib.request, 'urlopen', side_effect=AssertionError('network')):
            with self.assertRaisesRegex(RuntimeError, 'Checksum mismatch'):
                builder.asset(self.work, 'source.tar.gz', 'https://example.invalid/source', self.digest, False)


if __name__ == '__main__':
    unittest.main()
