"""The command encoder's ring (engine/gfx/vk_android/vka_enc.c) has room past its end that no record uses: Qualcomm's driver reads past the end of a call's arrays,
and a record that ended at the ring's last bytes had it read the allocator's guard page (SIGSEGV in vulkan.adreno.so on the vk-enc thread;
peanuts-docs/reference/rendering.md, "Qualcomm's driver reads past the command encoder's ring (Android)")."""
import re
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ENC_WORKER_RS = REPO / 'crates/rt-vk-backend/src/enc_worker.rs'
ENC_RS = REPO / 'crates/rt-vk-backend/src/enc.rs'


class EncoderRing(unittest.TestCase):
    def setUp(self):
        self.worker_rs = ENC_WORKER_RS.read_text(encoding='utf-8')
        self.rs = ENC_RS.read_text(encoding='utf-8')

    def body(self, text, head):
        i = text.index(head)
        return text[i:text.index('\n    }\n', i)]

    def test_room_size(self):
        m = re.search(r'pub const PN_VKB_ENC_RING_ROOM: usize = (\d+);', self.rs)
        self.assertIsNotNone(m, 'PN_VKB_ENC_RING_ROOM is defined')
        self.assertGreaterEqual(int(m.group(1)), 64, 'room for a driver read of several 16-byte pieces past the last array')

    def test_allocation_has_the_room_zeroed(self):
        alloc = self.body(self.rs, 'fn alloc_ring(&self) -> bool {')
        self.assertIn('PN_VKB_ENC_RING + PN_VKB_ENC_RING_ROOM', alloc)
        self.assertIn('alloc_zeroed(layout)', alloc)

    def test_records_stay_inside_the_ring(self):
        # rec_alloc wraps at PN_VKB_ENC_RING, not at RING + RING_ROOM: the room is never handed to a record
        alloc = self.body(self.rs, 'fn rec_alloc(&self, id: u32, n: usize, log_stall: bool) -> *mut PnVkbEncHdr {')
        self.assertIn('if pos + n64 > ring {', alloc)
        self.assertNotIn('RING_ROOM', alloc)
        self.assertIn('tail % ring_len', self.worker_rs, 'the encoder thread reads records modulo PN_VKB_ENC_RING')


if __name__ == '__main__':
    unittest.main()
