"""Parse the selected wgpu adapter record from a Play log."""

import io
import json
import re

MARKER = "[gpu] selected_adapter="
PHYSICAL_BACKENDS = {"Vulkan", "Metal", "Dx12", "Gl"}
PHYSICAL_TYPES = {"DiscreteGpu", "IntegratedGpu"}
ADAPTER_FIELDS = (
    "name", "device_type", "backend", "pid", "vendor", "device",
    "device_pci_bus_id", "driver", "driver_info",
)
SOFTWARE_NAMES = re.compile(
    r"lavapipe|llvmpipe|swiftshader|\bwarp\b|microsoft basic render driver|"
    r"software rasterizer|software renderer|softpipe|swrast|mesa.*software",
    re.IGNORECASE,
)
PCI_BDF = re.compile(r"[0-9a-f]{4}:[0-9a-f]{2}:(?P<device>[0-9a-f]{2})\.[0-7]")


def empty(status):
    return {
        "name": None,
        "device_type": None,
        "backend": None,
        "pid": None,
        "vendor": None,
        "device": None,
        "device_pci_bus_id": None,
        "driver": None,
        "driver_info": None,
        "hardware": False,
        "identity_complete": False,
        "status": status,
    }


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def adapter_record(record):
    try:
        value, end = json.JSONDecoder(object_pairs_hook=unique_object).raw_decode(record)
        if record[end:].strip() or not isinstance(value, dict):
            raise ValueError("invalid adapter record")
        if set(value) != set(ADAPTER_FIELDS):
            raise ValueError("invalid adapter schema")

        strings = ("name", "device_type", "backend", "device_pci_bus_id", "driver", "driver_info")
        if any(not isinstance(value[key], str) for key in strings):
            raise ValueError("invalid adapter string field")
        if any(not value[key] or value[key] != value[key].strip()
               for key in ("name", "device_type", "backend")):
            raise ValueError("missing or padded adapter label")
        if any(not isinstance(value[key], int) or isinstance(value[key], bool) or
               not 0 <= value[key] <= 0xFFFFFFFF for key in ("vendor", "device")):
            raise ValueError("invalid adapter identifier")
        if (not isinstance(value["pid"], int) or isinstance(value["pid"], bool) or
                not 1 <= value["pid"] <= 0xFFFFFFFF):
            raise ValueError("invalid adapter pid")
        for key in strings:
            value[key].encode("utf-8")
    except (ValueError, RecursionError):
        return empty("malformed")

    software = (value["device_type"] == "Cpu" or value["backend"] == "Noop" or
                SOFTWARE_NAMES.search(value["name"]) or SOFTWARE_NAMES.search(value["driver"]))
    hardware = (not software and value["device_type"] in PHYSICAL_TYPES and
                value["backend"] in PHYSICAL_BACKENDS)
    pci = value["device_pci_bus_id"]
    pci_match = PCI_BDF.fullmatch(pci)
    valid_pci = pci_match is not None and int(pci_match["device"], 16) <= 0x1F
    identity_complete = (
        hardware and value["vendor"] > 0 and value["device"] > 0 and
        valid_pci and value["driver"].strip() not in ("", "?") and
        value["driver_info"].strip() not in ("", "?")
    )
    return {
        **{key: value[key] for key in ADAPTER_FIELDS},
        "hardware": bool(hardware),
        "identity_complete": bool(identity_complete),
        "status": "hardware" if hardware else "software" if software else "unknown",
    }


def marker_record(line):
    if isinstance(line, bytes):
        if not line.startswith(MARKER.encode("ascii")):
            return None
        line = line.decode("utf-8")
    elif isinstance(line, str):
        if not line.startswith(MARKER):
            return None
        line.encode("utf-8")
    else:
        raise TypeError("adapter log lines must be bytes or strings")
    return line[len(MARKER):].rstrip("\r\n")


def parse_adapter(log_bytes):
    """Return the sole selected-adapter record, consuming byte or line streams."""
    lines = io.BytesIO(log_bytes) if isinstance(log_bytes, bytes) else log_bytes
    records = []
    try:
        for line in lines:
            record = marker_record(line)
            if record is not None:
                records.append(record)
                if len(records) == 2:
                    return empty("duplicate")
    except (UnicodeDecodeError, UnicodeEncodeError, TypeError):
        return empty("malformed")

    if not records:
        return empty("missing")
    return adapter_record(records[0])
