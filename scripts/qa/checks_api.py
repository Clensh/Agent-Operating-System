"""Check the installed Python binding with live references and multiple threads."""
import concurrent.futures
import copy
import pickle
import sys
import unittest

assert __debug__
sys.path.insert(0, sys.argv.pop(1))
from aos_checks import json, records


class Checks(unittest.TestCase):
    def test_json(self):
        with json(b'[{"n":1,"a":true},{"":"z"}]', count=2) as ref:
            ref.assert_equal(b'{"":"z"}', 2)
            ref.assert_equal(b'{"a":true,"n":1}', 1)
            self.assertEqual(ref.first_difference(b'{"a":true,"n":2}', 1), 15)
            with self.assertRaises(AssertionError):
                ref.assert_equal(b'{"a":true,"n":2}', 1)
            for i in [3, 0, '1', 1.5, True, 2**32 + 1]:
                with self.assertRaises((ValueError, TypeError)):
                    ref.first_difference(b'{"":"z"}', i)
        ref.close()
        with self.assertRaises(RuntimeError):
            ref.assert_equal(b'{"":"z"}', 2)

    def test_errors_are_not_mismatches(self):
        with self.assertRaises(ValueError):
            json(br'{"x":1,"\u0078":1}')
        with self.assertRaises(ValueError):
            json(b"[]", count=1)
        with self.assertRaises(ValueError):
            records(b"test\n", delimiter=13)
        with self.assertRaises(ValueError):
            json(b"1", max_mib=2**32+1)
        with json(b'{"x":1}') as ref:
            for bad in [bytearray(b'{}'), memoryview(b'{}'), '{}', 0, None]:
                with self.assertRaises(TypeError):
                    ref.first_difference(bad)
            with self.assertRaises(ValueError):
                ref.first_difference(b'x' * (2**20+1))
            for bad in [b'', b'{"x":1.0}', b'{"x":1}\0']:
                with self.assertRaises(AssertionError):
                    ref.assert_equal(bad)
            with concurrent.futures.ThreadPoolExecutor(4) as pool:
                matches = pool.map(ref.first_difference, [br'{"\u0078":1}'] * 80)
                self.assertEqual(list(matches), [None] * 80)

    def test_native_ownership_cannot_be_copied(self):
        with json(b"true") as ref:
            for clone in (copy.copy, copy.deepcopy, pickle.dumps):
                with self.assertRaises(TypeError):
                    clone(ref)
            ref.assert_equal(b"true")

    def test_binary_records(self):
        for delimiter in [0, 10]:
            sep = bytes([delimiter])
            with records(sep.join((b'a', b'b', b'a', b'', b'')), delimiter=delimiter) as ref:
                ref.assert_equal(sep.join((b'', b'a', b'a', b'b', b'')))
                with self.assertRaises(AssertionError):
                    ref.assert_equal(sep.join((b'a', b'a', b'a', b'', b'')))
                with self.assertRaises(ValueError):
                    ref.first_difference(b'', 1)


if __name__ == "__main__":
    unittest.main()
