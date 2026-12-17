import json
import unittest

from selected_adapter import parse_adapter


def adapter_line(value):
    return "[gpu] selected_adapter=" + json.dumps(value)


def record(name="AMD", device_type="DiscreteGpu", backend="Vulkan", **changes):
    value = {
        "name": name,
        "device_type": device_type,
        "backend": backend,
        "pid": 42,
        "vendor": 0x1002,
        "device": 0x744C,
        "device_pci_bus_id": "0000:03:00.0",
        "driver": "AMD RADV",
        "driver_info": "Mesa 24.1.0",
    }
    value.update(changes)
    return adapter_line(value)


class SelectedAdapter(unittest.TestCase):
    def test_legacy_marker_and_icd_environment_alone(self):
        self.assertEqual(parse_adapter((record() + "\n").encode())["status"], "hardware")
        self.assertEqual(parse_adapter(b"VK_ICD_FILENAMES=/tmp/icd.json\n")["status"], "missing")

    def test_only_line_start_markers_are_evidence(self):
        result = parse_adapter(("[game] message: " + record() + "\n").encode())
        self.assertEqual(result["status"], "missing")
        result = parse_adapter(("noise\n" + record() + "\n").encode())
        self.assertEqual(result["name"], "AMD")

    def test_device_classification_examples(self):
        examples = (
            ("CPU", "Cpu", "Vulkan", "software"),
            ("llvmpipe (LLVM 15)", "DiscreteGpu", "Vulkan", "software"),
            ("lavapipe", "DiscreteGpu", "Vulkan", "software"),
            ("SwiftShader Device", "DiscreteGpu", "Vulkan", "software"),
            ("Microsoft Basic Render Driver", "DiscreteGpu", "Dx12", "software"),
            ("WARP", "DiscreteGpu", "Dx12", "software"),
            ("Adapter", "Other", "Gl", "unknown"),
            ("Virtual GPU", "VirtualGpu", "Vulkan", "unknown"),
            ("Adapter", "DiscreteGpu", "Noop", "software"),
        )
        for name, kind, backend, expected in examples:
            with self.subTest(name=name, kind=kind, backend=backend):
                result = parse_adapter((record(name, kind, backend) + "\n").encode())
                self.assertEqual(result["status"], expected)
                self.assertEqual(result["hardware"], expected == "hardware")

    def test_preserves_all_selected_adapter_fields_and_identity_completeness(self):
        result = parse_adapter((record() + "\n").encode())
        self.assertEqual(result["pid"], 42)
        self.assertEqual(result["vendor"], 0x1002)
        self.assertEqual(result["device"], 0x744C)
        self.assertEqual(result["device_pci_bus_id"], "0000:03:00.0")
        self.assertEqual(result["driver"], "AMD RADV")
        self.assertEqual(result["driver_info"], "Mesa 24.1.0")
        self.assertTrue(result["identity_complete"])

    def test_software_driver_classification_and_original_hardware_fields(self):
        result = parse_adapter((record(driver="llvmpipe LLVM 15") + "\n").encode())
        self.assertEqual(result["status"], "software")
        self.assertFalse(result["hardware"])
        self.assertEqual(result["device_type"], "DiscreteGpu")
        self.assertEqual(result["driver"], "llvmpipe LLVM 15")
        self.assertFalse(result["identity_complete"])

    def test_incomplete_hardware_identity_is_diagnostic_only(self):
        cases = ({"vendor": 0}, {"device": 0}, {"device_pci_bus_id": "  "})
        for changes in cases:
            with self.subTest(changes=changes):
                result = parse_adapter((record(**changes) + "\n").encode())
                self.assertEqual(result["status"], "hardware")
                self.assertTrue(result["hardware"])
                self.assertFalse(result["identity_complete"])
        for field in ("driver", "driver_info"):
            result = parse_adapter((record(**{field: ""}) + "\n").encode())
            self.assertTrue(result["hardware"])
            self.assertFalse(result["identity_complete"])

    def test_u32_maximum_values_are_preserved(self):
        maximum = 2**32 - 1
        result = parse_adapter((record(pid=maximum, vendor=maximum, device=maximum) + "\n").encode())
        self.assertEqual(result["status"], "hardware")
        self.assertEqual(result["pid"], maximum)
        self.assertEqual(result["vendor"], maximum)
        self.assertEqual(result["device"], maximum)
        self.assertTrue(result["identity_complete"])

    def test_schema_rejects_partial_and_malformed_field_types(self):
        valid = json.loads(record().split("=", 1)[1])
        bad_records = []
        for key in valid:
            partial = dict(valid)
            del partial[key]
            bad_records.append(json.dumps(partial))
        for key, value in (("pid", 0), ("pid", -1), ("pid", 2**32),
                           ("pid", True), ("vendor", -1), ("vendor", 2**32),
                           ("vendor", False), ("device", 1.5), ("device", True),
                           ("name", 1), ("name", " "), ("name", " AMD"),
                           ("device_type", None), ("device_type", ""),
                           ("backend", []), ("backend", ""),
                           ("device_pci_bus_id", 7), ("driver", False),
                           ("driver_info", {})):
            malformed = dict(valid)
            malformed[key] = value
            bad_records.append(json.dumps(malformed))
        for payload in bad_records:
            with self.subTest(payload=payload):
                parsed = parse_adapter(("[gpu] selected_adapter=" + payload + "\n").encode())
                self.assertEqual(parsed["status"], "malformed")

    def test_duplicate_json_keys_are_rejected(self):
        raw = (b'[gpu] selected_adapter={"name":"AMD","device_type":"DiscreteGpu",'
               b'"backend":"Vulkan","pid":42,"vendor":4098,"device":29772,'
               b'"device_pci_bus_id":"0000:03:00.0","driver":"AMD RADV",'
               b'"driver_info":"Mesa","driver_info":"other"}\n')
        self.assertEqual(parse_adapter(raw)["status"], "malformed")

    def test_malformed_unicode_trailing_data_and_duplicate_fail_closed(self):
        valid = record()
        malformed = (
            b"[gpu] selected_adapter={\"name\":\"AMD\",\"device_type\":\"DiscreteGpu\",\"backend\":\"Vulkan\"} junk\n",
            ("[gpu] selected_adapter=" + record(name="\ud800") + "\n").encode("utf-8", "surrogatepass"),
        )
        for raw in malformed:
            with self.subTest(raw=raw):
                self.assertEqual(parse_adapter(raw)["status"], "malformed")
        self.assertEqual(parse_adapter((valid + "\n" + valid + "\n").encode())["status"], "duplicate")

    def test_raw_bytes_scan_does_not_decode_unrelated_binary_lines(self):
        raw = b"\xff\xfe unrelated binary\n" + record().encode() + b"\n"
        self.assertEqual(parse_adapter(raw)["name"], "AMD")

    def test_iterable_is_consumed_as_stream(self):
        class Lines:
            def __iter__(self):
                yield record() + "\n"
        self.assertEqual(parse_adapter(Lines())["status"], "hardware")

    def test_identity_requires_real_driver_fields_and_valid_pci_bdf(self):
        incomplete = (
            {"driver": "?"}, {"driver_info": "?"}, {"driver": ""},
            {"driver_info": " "}, {"device_pci_bus_id": "?"},
            {"device_pci_bus_id": "0000:03:20.0"},
            {"device_pci_bus_id": "0000:03:00.8"},
            {"device_pci_bus_id": "0000:03:0g.0"},
            {"device_pci_bus_id": "000:03:00.0"},
            {"device_pci_bus_id": "0000:3:00.0"},
            {"device_pci_bus_id": "0000:03:00"},
        )
        for changes in incomplete:
            with self.subTest(changes=changes):
                result = parse_adapter((record(**changes) + "\n").encode())
                self.assertEqual(result["status"], "hardware")
                self.assertTrue(result["hardware"])
                self.assertFalse(result["identity_complete"])
                for key, value in changes.items():
                    self.assertEqual(result[key], value)

    def test_valid_pci_bdf_boundaries_are_complete(self):
        for pci in ("0000:00:00.0", "ffff:ff:1f.7"):
            with self.subTest(pci=pci):
                result = parse_adapter((record(device_pci_bus_id=pci) + "\n").encode())
                self.assertEqual(result["status"], "hardware")
                self.assertTrue(result["identity_complete"])


if __name__ == "__main__":
    unittest.main()
