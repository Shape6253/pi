"""Synthetic CPCK v10 caches through the loose, SARC and ZIP shader scan paths."""
from contextlib import redirect_stdout
import importlib.util
import io
import os
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile


def stage_payload(split, stage=0, code_size=0xc0, prefix=0):
    code = bytearray(code_size)
    code[:4] = split.GFX_MAGIC
    struct.pack_into('<I', code, 0x30, (0x0461, 0x1462)[stage])
    ctl = bytearray(0x880)
    ctl[:4] = split.CTL_MAGIC
    struct.pack_into('<I', ctl, 0x20, len(ctl))
    struct.pack_into('<I', ctl, 0x704, len(code))
    descriptor = bytearray(0x60)
    ctl_offset = len(descriptor) + len(code)
    struct.pack_into('<I', descriptor, 0x10, ctl_offset + len(ctl))
    struct.pack_into('<III', descriptor, 0x54, len(code), len(ctl), ctl_offset)
    return bytes([0, stage]) + bytes(prefix) + descriptor + code + ctl


def literals(data):
    return struct.pack('<I', len(data)) + b''.join(
        b'\xff' + data[offset:offset + 8] for offset in range(0, len(data), 8)
    )


def cache(body, alias=False, raw=bytes(32)):
    stored = literals(body)
    rows = [(0, 0x0c000000 | len(stored), 16), (1, 0x20000000 | len(raw), 16 + len(stored))]
    if alias:
        rows.append((2, rows[0][1], rows[0][2]))
    return (b'CPCK' + struct.pack('<III', 10, len(rows), 16 + len(stored) + len(raw))
            + stored + raw + b''.join(struct.pack('<III', *row) for row in rows))


def sarc(data):
    name = b'vertex.fxcb\0'
    sfat = b'SFAT' + struct.pack('<HHI4I', 12, 1, 0x65, 0, 1 << 24, 0, len(data))
    sfnt = b'SFNT' + struct.pack('<HH', 8, 0) + name
    offset = 0x50
    header = b'SARC' + struct.pack('<HHIIHH', 0x14, 0xfeff, offset + len(data), offset, 0x100, 0)
    return (header + sfat + sfnt).ljust(offset, b'\0') + data


class CpckCache(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        source = Path(__file__).resolve().parents[2] / 'dm/gfx/tools/shader_split.py'
        spec = importlib.util.spec_from_file_location('shader_split_cpck_test', source)
        cls.split = importlib.util.module_from_spec(spec)
        with tempfile.TemporaryDirectory() as profile:
            (Path(profile) / 'game.tsv').write_text(
                'shader_groups\t/Shaders/=shader\nshader_note\tSynthetic CPCK fixtures\n', encoding='utf-8')
            with patch.dict(os.environ, {'DM_GAME': profile}), patch.object(sys, 'path', sys.path.copy()):
                spec.loader.exec_module(cls.split)

    def test_loose_and_zip_members_have_the_same_keys(self):
        data = cache(stage_payload(self.split), alias=True)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            loose = root / 'vertex.fxcb'
            loose.write_bytes(data)
            packed = root / 'shadercache.pak'
            with zipfile.ZipFile(packed, 'w', compression=zipfile.ZIP_DEFLATED) as out:
                out.writestr('Shaders/Cache/vertex.fxcb', data)
                out.writestr('Shaders/Cache/lookup.bin', cache(stage_payload(self.split, stage=1)))
            jobs, _ = self.split.zip_jobs([(str(packed), packed.name)])
            loose_keys = self.split.scan_file((str(loose), loose.name))[1]
            zip_keys = {key: value for job in jobs for key, value in self.split.scan_file(job)[1].items()}
        self.assertEqual(len(list(self.split.cpck_cache_shaders(data, 'vertex.fxcb'))), 1)
        self.assertEqual(len(loose_keys), 1)
        self.assertEqual(loose_keys.keys(), zip_keys.keys())
        self.assertEqual(next(iter(zip_keys.values()))[1], 'vs')

    def test_sarc_with_only_a_named_cache(self):
        data = cache(stage_payload(self.split))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'shaders.sarc'
            path.write_bytes(sarc(data))
            _, keys, _, extra = self.split.scan_file((str(path), path.name))
        self.assertEqual(extra, {})
        self.assertEqual([(v[0], v[1]) for v in keys.values()], [('/shaders.sarc/vertex.fxcb#CPCK@0x10', 'vs')])

    def test_compressed_magics_still_reach_the_reader(self):
        # A flag byte splits both NVN magics here, as compression does in a real cache: only the CPCK checks can route the file.
        data = cache(stage_payload(self.split, prefix=5))
        self.assertNotIn(self.split.GFX_MAGIC, data)
        self.assertNotIn(self.split.CTL_MAGIC, data)
        for name, blob, source in (('vertex.fxcb', data, '/vertex.fxcb#CPCK@0x10'),
                                   ('shaders.sarc', sarc(data), '/shaders.sarc/vertex.fxcb#CPCK@0x10')):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / name
                path.write_bytes(blob)
                _, keys, _, extra = self.split.scan_file((str(path), path.name))
                self.assertEqual(extra, {})
                self.assertEqual([(v[0], v[1]) for v in keys.values()], [(source, 'vs')])

    def test_slct_scan_skips_only_cpck_caches(self):
        # The same bytes hold an SLCT magic by chance in a raw row. Only the .fxcb name makes them a cache.
        data = cache(stage_payload(self.split), raw=b'SLCT\x03\x10\0\0'.ljust(32, b'\0'))
        marker = ('SLCT', 'vs', b'', b'')
        with patch.object(self.split, 'slct_shaders', return_value=[marker]) as slct:
            found = []
            self.split.scan_blob(data, 'vertex.fxcb', found)
            slct.assert_not_called()
            self.assertEqual([source for source, *_ in found], ['vertex.fxcb#CPCK@0x10'])
            found = []
            self.split.scan_blob(data, 'lookup.bin', found)
            slct.assert_called_once_with(data, data.index(b'SLCT'), 'lookup.bin')
            self.assertIn(marker, found)

    def test_bad_zip_member_preserves_both_neighbors(self):
        vertex = cache(stage_payload(self.split))
        pixel = cache(stage_payload(self.split, stage=1))
        damaged = bytearray(pixel)
        # Its valid first record is yielded before the second record fails.
        struct.pack_into('<I', damaged, len(damaged) - 8, 0x7f000020)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'cache.zip'
            with zipfile.ZipFile(path, 'w') as archive:
                archive.writestr('before.fxcb', vertex)
                archive.writestr('damaged.fxcb', damaged)
                archive.writestr('after.fxcb', pixel)
                archive.writestr('also-damaged.fxcb', damaged)
            jobs, _ = self.split.zip_jobs([(str(path), path.name)], parts=1)
            job, = jobs
            with redirect_stdout(io.StringIO()) as log:
                _, keys, _, extra = self.split.scan_file(job)
        self.assertEqual({(v[1], v[0]) for v in keys.values()}, {
            ('vs', '/cache.zip/before.fxcb#CPCK@0x10'),
            ('ps', '/cache.zip/after.fxcb#CPCK@0x10'),
        })
        kind, first, count = extra
        self.assertEqual((kind, count), ('unreadable', 2))
        self.assertIn('cache.zip/damaged.fxcb', first)
        self.assertIn(first, log.getvalue())
        self.assertIn('cache.zip/also-damaged.fxcb', log.getvalue())

    def test_lzss_overlapping_reference_and_exact_input(self):
        data = struct.pack('<I', 6) + bytes([1, 65, 0xee, 0xf2])
        self.assertEqual(self.split.cpck_lzss(data, 'test'), b'AAAAAA')
        for bad in (data[:-1], data + b'\0'):
            with self.assertRaises(SystemExit):
                self.split.cpck_lzss(bad, 'test')

    def test_lzss_ring_starts_with_spaces(self):
        # One back reference to ring offset 0, which nothing has written yet.
        self.assertEqual(self.split.cpck_lzss(struct.pack('<I', 3) + bytes([0, 0, 0]), 'test'), b'   ')

    def test_stage_requires_a_complete_first_instruction(self):
        for stage in (0, 1):
            with self.subTest(stage=stage):
                with self.assertRaises(SystemExit):
                    list(self.split.cpck_cache_shaders(cache(stage_payload(self.split, stage, 0x8f)), 'short.fxcb'))
                record, = self.split.cpck_cache_shaders(cache(stage_payload(self.split, stage, 0x90)), 'minimal.fxcb')
                self.assertEqual(record[1], ('vs', 'ps')[stage])

    def test_descriptor_cannot_overlap_stage_byte(self):
        payload = stage_payload(self.split)
        for removed in (1, 2):
            with self.subTest(removed=removed), self.assertRaises(SystemExit):
                list(self.split.cpck_cache_shaders(cache(payload[removed:]), 'short-prefix.fxcb'))

    def test_bad_directory_or_descriptor_is_rejected(self):
        data = cache(stage_payload(self.split, stage=1))
        self.assertEqual(list(self.split.cpck_cache_shaders(data, 'pixel.fxcb'))[0][1], 'ps')
        payload = bytearray(stage_payload(self.split, stage=1))
        payload[2 + 0x5c] ^= 1
        damaged = bytearray(data)
        struct.pack_into('<I', damaged, len(damaged) - 4, 17)
        for bad in (data[:-1], damaged, cache(bytes(payload))):
            with self.assertRaises(SystemExit):
                list(self.split.cpck_cache_shaders(bad, 'test.fxcb'))


if __name__ == '__main__':
    unittest.main()
