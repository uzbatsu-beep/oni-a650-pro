import csv
import json
import re
import sys
import unittest
from decimal import Decimal
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(TOOLS))
from validate_drive_profile import ProfileError, ROOT, SCHEMA, read_json, unique_object, validate

A650M = ROOT / "profiles/oni-a650m-r3.odp.json"
EXAMPLE = ROOT / "profiles/examples/read-only.odp.json"


class DriveProfiles(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.schema = read_json(SCHEMA)

    def test_offline_profiles(self):
        for path in (EXAMPLE, A650M):
            with self.subTest(path=path):
                validate(read_json(path), self.schema)

    def test_catalog_matches_windows_baseline(self):
        profile = read_json(A650M)
        with (ROOT / "src-tauri/data/parameters.csv").open(encoding="utf-8", newline="") as f:
            rows = {r["param_id"]: r for r in csv.DictReader(f)}
        ui_source = (ROOT / "ui/index.html").read_text(encoding="utf-8")
        ui_rows = {p["id"]: p for p in json.loads(re.search(r"const PARAM_CATALOG = (.+?);\n", ui_source)[1])}
        self.assertEqual(len(rows), 617)
        self.assertEqual(profile["parameters"].keys(), rows.keys())
        self.assertEqual(rows.keys(), ui_rows.keys())
        for key, row in rows.items():
            with self.subTest(key=key):
                p = profile["parameters"][key]
                ui = ui_rows[key]
                self.assertEqual((p["group"], p["name"], p["area"], p["address"], p["unit"], p["scale"]),
                                 (row["group"], row["name"], "holding", int(row["modbus_address"], 16),
                                  row["unit"], Decimal(row["scale"])))
                self.assertEqual(p["address"], int(ui["ram"], 16))
                self.assertEqual(p.get("eeprom_address"), None if ui["ee"] == "—" else int(ui["ee"], 16))
                self.assertEqual(p["type"], {"uint16":"u16","int16":"i16","enum16":"enum16"}[row["data_type"]])
                self.assertEqual(p["access"], ["read_only","at_stop","during_run"][ui["rwMode"]])
                self.assertEqual(p["access"] == "read_only", row["access"] == "R")
                if row["enum_values"]:
                    self.assertEqual(profile["enums"][p["choices"]],
                                     dict(item.split("=", 1) for item in row["enum_values"].split(";")))
                default = row["default_value"]
                self.assertEqual(p["default"], None if default == "" else "variant" if default == "----" else Decimal(default))
                for side in ("min", "max"):
                    text = row[side+"_value"]
                    if re.fullmatch(r"-?[FH]\d\d\.\d\d", text):
                        self.assertEqual(p[side], {"parameter":text.lstrip("-"), "sign":-1 if text.startswith("-") else 1,
                                                  "resolution":"fresh_value" if key in ("H00.02","H00.03") else "unresolved"})
                    else:
                        self.assertEqual(p[side], Decimal(text))

    def test_monitor_and_storage_reference_vectors(self):
        p = read_json(A650M)
        fields = p["parameters"] | p["service_points"]
        plans = {k:[(fields[r["first"]]["address"],r["words"]) for r in v["requests"]] for k,v in p["poll_plans"].items()}
        self.assertEqual(plans["block7"], [(0x3000, 7)])
        self.assertEqual(plans["block4"], [(0x3000, 4), (0x3006, 1)])
        self.assertEqual(plans["single"], [(a, 1) for a in (0x3000,0x2100,0x2102,0x2101,0x3003,0x3006,0x3002,0x3001)])
        for transport in ("serial_rtu", "rtu_over_tcp"):
            self.assertEqual(p["transports"][transport]["methods"], ["single"])
            self.assertEqual(p["transports"][transport]["periods_ms"], [350])
        self.assertIn(50, p["transports"]["modbus_tcp"]["periods_ms"])
        self.assertEqual(fields["U00.00"]["type"], "i16")
        self.assertEqual(int.from_bytes(bytes.fromhex("ec78"), "big", signed=True)*fields["U00.00"]["scale"], -50)
        self.assertEqual((fields["H00.02"]["address"], fields["H00.02"]["eeprom_address"]), (0x4002,0xC002))
        self.assertEqual(p["persistence"]["exclude"], ["F08.30","F18.30"])
        self.assertEqual({k for k,v in fields.items() if k.startswith("H00.") and v["access"]=="read_only"},
                         {"H00.30","H00.39","H00.40"})
        self.assertEqual(set(p["writes"]["blocked_parameters"]), {"F00.00","F00.04","F00.05","F00.19","F00.24"})
        self.assertEqual(p["writes"]["state_point"], "state")
        self.assertEqual(fields["state"]["address"], 0x2100)
        self.assertEqual(p["writes"]["parameter_states"], [{"state":"stopped"},
                         {"state":"setup","also_check":{"point":"U00.00","raw_equals":0,"recheck_state":True}}])
        self.assertEqual({key: p["semantics"]["states"][key]["raw"] for key in ("setup","running","stopped","faulted")},
                         {"setup":0,"running":1,"stopped":4,"faulted":6})
        self.assertEqual({k:v["raw"] for k,v in p["writes"]["commands"].items()},
                         {"forward":1,"reverse":2,"decelerate_stop":5,"coast_stop":6,"reset_fault":7})
        for key in ("forward","reverse"):
            self.assertEqual(p["writes"]["commands"][key]["states"], ["running","stopped"])
        self.assertEqual(p["writes"]["commands"]["reset_fault"]["states"], ["stopped","faulted"])

    def test_invalid_profiles_fail_at_the_offending_field(self):
        cases = [
            (["schema_version"], "2.0", "schema_version"),
            (["parameters","U00.01","address"], 0x3000, "address"),
            (["parameters","H00.02","eeprom_address"], 0x4000, "eeprom_address"),
            (["parameters","H00.02","min","parameter"], "missing", "min"),
            (["parameters","U00.02","unit"], "A", "output_voltage"),
            (["parameters","F04.00","choices"], "absent", "choices"),
            (["parameters","F14.16","catalog_anomalies"], ["default_outside_range"], "discrepancies"),
            (["device","probe"], "control", "probe"),
            (["poll_plans","block7","requests",0,"words"], 125, "undocumented"),
            (["transports","serial_rtu","default_method"], "block7", "default_method"),
            (["writes","commands","forward","point"], "U00.00", "write port"),
            (["writes","commands","reverse","states"], ["missing"], "states"),
            (["parameters","H00.02","area"], "input", "read-only"),
            (["persistence","on_unknown"], "retry", "persistence"),
        ]
        for path, replacement, message in cases:
            with self.subTest(path=path):
                profile = read_json(A650M)
                item = profile
                for key in path[:-1]:
                    item = item[key]
                item[path[-1]] = replacement
                with self.assertRaisesRegex(ProfileError, message):
                    validate(profile, self.schema)

    def test_two_word_boundaries_and_identity(self):
        p = read_json(EXAMPLE)
        point = p["parameters"]["speed"]
        self.assertEqual(point["word_order"], "low_high")
        point["address"] = 65534
        validate(p, self.schema)
        point["address"] = 65535
        with self.assertRaisesRegex(ProfileError, "exceeds address"):
            validate(p, self.schema)
        point["address"] = 17
        p["poll_plans"]["read_speed"]["requests"][0]["words"] = 1
        with self.assertRaisesRegex(ProfileError, "splits"):
            validate(p, self.schema)
        p = read_json(A650M)
        match = {"point":"status", "mask":3, "expected":1}
        p["device"]["identity"] = {"all_of":[match]}
        validate(p, self.schema)
        p["device"]["identity"]["all_of"].append(dict(match, expected=2))
        with self.assertRaisesRegex(ProfileError, "contradictory"):
            validate(p, self.schema)

    def test_alternate_persistence_contracts(self):
        # These in-memory mutations exercise the format only, not A650M behavior.
        p = read_json(A650M)
        p["persistence"] = {"kind":"direct_fc06","scope":"one_parameter","verify":"fresh_readback",
                            "on_unknown":"stop_no_retry"}
        validate(p, self.schema)
        p["service_points"]["save"] = dict(p["service_points"]["control"], address=6500, access="persist")
        p["persistence"] = {"kind":"commit_fc06","scope":"whole_device","point":"save","raw":1,
                            "states":["stopped"], "on_unknown":"stop_no_retry",
                            "verify":{"busy":{"point":"status","mask":4,"expected":4},
                                      "complete":{"point":"status","mask":4,"expected":0},
                                      "interval_ms":100,"timeout_ms":2000}}
        validate(p, self.schema)
        p["persistence"]["verify"]["complete"]["expected"] = 4
        with self.assertRaisesRegex(ProfileError, "mutually exclusive"):
            validate(p, self.schema)
        p["persistence"]["point"] = "control"
        with self.assertRaisesRegex(ProfileError, "dedicated"):
            validate(p, self.schema)

    def test_read_only_and_invalid_json(self):
        example = read_json(EXAMPLE)
        example["persistence"] = read_json(A650M)["persistence"]
        with self.assertRaisesRegex(ProfileError, "write guards"):
            validate(example, self.schema)
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            json.loads('{"address":1,"address":2}', object_pairs_hook=unique_object)


if __name__ == "__main__":
    unittest.main()
