"""Offline structural and cross-reference checks for equipment profiles."""
import argparse
import json
from decimal import Decimal
from pathlib import Path

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "profiles/schema/drive-profile-v1.schema.json"


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate JSON key {key!r}")
        obj[key] = value
    return obj


def read_json(path):
    def invalid_number(value):
        raise ValueError(f"invalid JSON number {value}")

    with Path(path).open(encoding="utf-8") as source:
        return json.load(source, object_pairs_hook=unique_object,
                         parse_float=Decimal, parse_constant=invalid_number)


class ProfileError(ValueError):
    pass


def require(condition, path, reason):
    if not condition:
        raise ProfileError(f"{path}: {reason}")


class Profile:
    def __init__(self, data):
        self.data = data
        self.parameters = data["parameters"]
        self.services = data["service_points"]
        self.points = {**self.parameters, **self.services}
        self.states = data["semantics"]["states"]
        self.addresses = {}

    def readable(self, point, path):
        require(point in self.points, path, f"unknown point {point!r}")
        value = self.points[point]
        require(value["access"] not in ("command", "setpoint", "persist"), path, f"{point} is a write port")
        return value

    def require_raw_word(self, point, path):
        value = self.readable(point, path)
        require(value["type"] in ("u16", "bits16", "enum16") and value["scale"] == 1,
                path, "requires an unscaled unsigned word")
        return value

    def check_addresses(self):
        require(not (self.parameters.keys() & self.services.keys()), "service_points", "ambiguous point ID")
        reserved = {}
        for key, point in self.points.items():
            section = "parameters" if key in self.parameters else "service_points"
            path = f"{section}.{key}"
            for field in ("address", "eeprom_address"):
                if field not in point:
                    continue
                wide = point["type"] in ("i32", "u32")
                require(("word_order" in point) == wide, path, "word_order required only for two-word values")
                require(not wide or (point["access"] == "read_only" and "eeprom_address" not in point),
                        path, "two-word points support reading only in schema 1.0")
                for offset in range(2 if wide else 1):
                    slot = (point["area"], point[field] + offset)
                    require(slot[1] <= 65535, path+"."+field, "point exceeds address space")
                    require(slot not in reserved, f"{path}.{field}", f"overlaps {reserved.get(slot)}")
                    reserved[slot] = f"{path}.{field}"
                    if field == "address":
                        self.addresses[slot] = key
            if point["area"] == "input":
                require(point["access"] in ("read", "read_only") and "eeprom_address" not in point,
                        path, "input registers are read-only")

    def check_parameters(self):
        enums = self.data["enums"]
        for key, choices in enums.items():
            require(all(int(code) <= 65535 for code in choices), f"enums.{key}", "value exceeds one word")
        for key, p in self.parameters.items():
            path = f"parameters.{key}"
            require(p["group"] in self.data["groups"], path+".group", "unknown group")
            require(("choices" in p) == (p["type"] == "enum16"), path+".choices", "enum/type mismatch")
            lower, upper = p["min"], p["max"]
            for side, bound in (("min", lower), ("max", upper)):
                if isinstance(bound, dict):
                    other = bound["parameter"]
                    require(other in self.parameters and (other != key or bound["resolution"] == "unresolved"), path+"."+side, f"invalid reference {other}")
                    if bound["resolution"] == "fresh_value":
                        target = self.parameters[other]
                        require(target["unit"] == p["unit"] and target["type"] in ("i16", "u16"),
                                path+"."+side, f"incompatible source {other}")
            low = None if isinstance(lower, dict) else lower
            high = None if isinstance(upper, dict) else upper
            require(low is None or high is None or low <= high, path, "min > max")

            def in_range(n):
                return (low is None or low <= n) and (high is None or n <= high)

            anomalies = set()
            default = p["default"]
            if default not in (None, "variant") and not in_range(default):
                anomalies.add("default_outside_range")
            if p["type"] == "enum16":
                require(p["choices"] in enums and p["scale"] == 1, path+".choices", "unknown enum or scaled enum")
                codes = {int(code) for code in enums[p["choices"]]}
                require(default in (None, "variant") or default in codes, path+".default", "unknown enum code")
                if any(not in_range(code) for code in codes):
                    anomalies.add("choice_outside_range")
            require(anomalies == set(p.get("catalog_anomalies", [])), path, f"catalog discrepancies: {sorted(anomalies)}")
            require(not anomalies or "note" in p, path+".note", "explain catalog discrepancy")

    def check_mask(self, match, path):
        self.require_raw_word(match["point"], path+".point")
        require(match["expected"] & ~match["mask"] == 0, path, "expected bits outside mask")

    def check_semantics(self):
        s = self.data["semantics"]
        self.readable(self.data["device"]["probe"], "device.probe")
        identity = self.data["device"]["identity"]
        if isinstance(identity, dict):
            masks = {}
            for i, match in enumerate(identity["all_of"]):
                at = f"device.identity.all_of[{i}]"
                self.check_mask(match, at)
                previous_mask, previous_value = masks.get(match["point"], (0, 0))
                overlap = match["mask"] & previous_mask
                require((match["expected"] ^ previous_value) & overlap == 0, at, "contradictory identity tests")
                masks[match["point"]] = previous_mask | match["mask"], previous_value | match["expected"]
        units = {"output_frequency": "Hz", "target_frequency": "Hz", "output_voltage": "V",
                 "dc_bus_voltage": "V", "output_current": "A"}
        for name, point in s["roles"].items():
            at = "semantics.roles."+name
            source = self.readable(point, at)
            if name in units:
                require(source["unit"] == units[name] and source["type"] in ("i16", "u16", "i32", "u32"),
                        at, f"requires a scalar in {units[name]}")

        state_codes = [state["raw"] for state in self.states.values()]
        require(len(set(state_codes)) == len(state_codes), "semantics.states", "duplicate state code")
        if self.states:
            require("drive_state" in s["roles"], "semantics.roles", "missing drive_state")
            self.require_raw_word(s["roles"]["drive_state"], "semantics.roles.drive_state")
        for attr in ("direction", "fault"):
            if attr in s:
                self.require_raw_word(s[attr]["point"], "semantics."+attr+".point")
        if "fault" in s:
            require(s["fault"]["fault_state"] in self.states, "semantics.fault.fault_state", "unknown state")
        if "frequency_representation" in s:
            f = s["frequency_representation"]
            p = self.readable(f["point"], "semantics.frequency_representation.point")
            selector = self.parameters.get(f["selector"], {})
            choices = self.data["enums"].get(selector.get("choices"), {})
            require(p["type"] == "i16" and str(f["signed_when"]) in choices and str(f["absolute_when"]) in choices
                    and f["signed_when"] != f["absolute_when"], "semantics.frequency_representation",
                    "requires signed point and two distinct selector values")

    def check_polling(self):
        plans = self.data["poll_plans"]
        for key, plan in plans.items():
            path = f"poll_plans.{key}"
            for i, request in enumerate(plan["requests"]):
                at = f"{path}.requests[{i}]"
                start = self.readable(request["first"], at)
                for address in range(start["address"], start["address"] + request["words"]):
                    slot = (start["area"], address)
                    require(slot in self.addresses, at, f"undocumented register {slot}")
                    last = self.readable(self.addresses[slot], at)
                if last["type"] in ("i32", "u32"):
                    require(start["address"] + request["words"] >= last["address"] + 2,
                            at, "request splits a two-word point")
            for point in plan.get("background", {}).get("points", []):
                field = self.readable(point, path+".background.points")
                require(field["type"] not in ("i32", "u32"), path+".background", "background expects one word")
        for key, transport in self.data["transports"].items():
            at = f"transports.{key}"
            methods = transport["methods"]
            require(set(methods) <= plans.keys(), at+".methods", "unknown poll plan")
            require(transport["default_method"] in methods, at+".default_method", "method is not offered")
            require(transport["default_period_ms"] in transport["periods_ms"], at+".default_period_ms",
                    "period is not offered")

    def check_writes(self):
        writes = self.data.get("writes")
        persist = self.data["persistence"]
        if writes is None:
            require(persist["kind"] == "none", "persistence", "persistence requires write guards")
            require(all(p["access"] == "read" for p in self.services.values()), "service_points",
                    "a read-only profile cannot expose command or setpoint ports")
            return
        self.require_raw_word(writes["state_point"], "writes.state_point")
        require(writes["state_point"] == self.data["semantics"]["roles"].get("drive_state") and self.states,
                "writes.state_point", "must use the decoded drive state")
        require(set(writes["blocked_parameters"]) <= self.parameters.keys(), "writes.blocked_parameters",
                "unknown parameter")
        for guard in writes["parameter_states"]:
            require(guard["state"] in self.states, "writes.parameter_states", "unknown state")
            if "also_check" in guard:
                field = self.readable(guard["also_check"]["point"], "writes.parameter_states.also_check.point")
                require(field["type"] not in ("i32", "u32"), "writes.parameter_states.also_check", "requires one word")
        guard_states = [g["state"] for g in writes["parameter_states"]]
        require(len(set(guard_states)) == len(guard_states), "writes.parameter_states", "ambiguous guards for state")
        claimed = set()
        for kind, access in (("commands", "command"), ("setpoints", "setpoint")):
            for key, op in writes[kind].items():
                at = f"writes.{kind}.{key}"
                point = self.services.get(op["point"], {})
                require(point.get("access") == access and point["area"] == "holding", at, "wrong write port")
                require(set(op["states"]) <= self.states.keys(), at+".states", "unknown state")
                if access == "command":
                    require(point["type"] == "u16" and point["scale"] == 1, at, "requires raw command word")
                else:
                    require(point["type"] == "u16" and op["raw_min"] <= op["raw_max"], at, "invalid unsigned setpoint bounds")
                slot = (op["point"], op.get("raw"))
                require(slot not in claimed, at, "ambiguous operation")
                claimed.add(slot)
        if persist["kind"] == "commit_fc06":
            port = self.services.get(persist["point"], {})
            require(port.get("access") == "persist" and port["type"] == "u16" and port["scale"] == 1,
                    "persistence.point", "requires a dedicated unsigned persistence port")
            require(set(persist["states"]) <= self.states.keys(), "persistence.states", "unknown state")
            check = persist["verify"]
            busy, complete = check["busy"], check["complete"]
            self.check_mask(busy, "persistence.verify.busy")
            self.check_mask(complete, "persistence.verify.complete")
            require(busy["point"] == complete["point"] and
                    ((busy["expected"] ^ complete["expected"]) & busy["mask"] & complete["mask"]) != 0,
                    "persistence.verify", "requires mutually exclusive busy and complete values on one point")
            require(check["interval_ms"] <= check["timeout_ms"], "persistence.verify", "interval exceeds timeout")
        if persist["kind"] == "direct_fc06":
            require(guard_states and any(v["access"] != "read_only" and k not in writes["blocked_parameters"]
                                        for k, v in self.parameters.items()), "persistence", "no writable parameters")
        if persist["kind"] == "mirror_fc06":
            require(bool(guard_states), "persistence", "missing parameter write guards")
            require(set(persist["exclude"]) <= self.parameters.keys(), "persistence.exclude", "unknown parameter")
            require(any("eeprom_address" in p and p["access"] != "read_only"
                        for k, p in self.parameters.items() if k not in (writes["blocked_parameters"] + persist["exclude"])),
                    "persistence", "no eligible mirrors")

    def validate(self):
        self.check_addresses()
        self.check_parameters()
        self.check_semantics()
        self.check_polling()
        self.check_writes()


def validate(data, schema):
    error = next(Draft202012Validator(schema).iter_errors(data), None)
    if error:
        raise ProfileError(f"{error.json_path}: {error.message}")
    Profile(data).validate()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profiles", nargs="+", type=Path)
    args = parser.parse_args()
    schema = read_json(SCHEMA)
    Draft202012Validator.check_schema(schema)
    for path in args.profiles:
        try:
            profile = read_json(path)
            validate(profile, schema)
        except (OSError, ValueError) as exc:
            parser.exit(1, f"{path}: {exc}\n")
        print(f"{profile['profile_id']} {profile['profile_version']}: OK ({len(profile['parameters'])} parameters)")


if __name__ == "__main__":
    main()
