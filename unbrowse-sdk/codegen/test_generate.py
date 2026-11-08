"""The generator's own tests: the files it writes are current and the same every run, and its schema readers turn the
manifest's shapes into the types both SDKs expect. Python 3.9+, the standard library only:

    python3 -m unittest discover -s unbrowse-sdk/codegen -p 'test_*.py'
"""

from __future__ import annotations

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import generate as gen

API = json.loads(gen.SPEC.read_text(encoding="utf-8"))


class OutputsTest(unittest.TestCase):
    def test_every_written_file_is_what_the_manifest_says(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = gen.main(["--check"])
        self.assertEqual(code, 0, err.getvalue())

    def test_the_same_manifest_writes_the_same_bytes(self):
        for path, make in gen.outputs():
            with self.subTest(path=path.name):
                self.assertEqual(make(API), make(API))

    def test_a_manifest_of_another_version_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            spec = Path(d) / "agent-api.json"
            spec.write_text(json.dumps({**API, "version": 3}), encoding="utf-8")
            with self.assertRaises(SystemExit) as e:
                gen.main(["--check", "--spec", str(spec)])
        self.assertIn("version 3", str(e.exception))

    def test_a_stale_file_is_named_and_nothing_is_written(self):
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "door_commands.zig"
            out.write_text("stale\n", encoding="utf-8")
            only = [(out, gen.zig_file)]
            err = io.StringIO()
            with mock.patch.object(gen, "outputs", lambda: only), mock.patch.object(gen, "ROOT", Path(d)), contextlib.redirect_stderr(err):
                code = gen.main(["--check"])
            self.assertEqual(code, 1)
            self.assertIn("door_commands.zig", err.getvalue())
            self.assertEqual(out.read_text(encoding="utf-8"), "stale\n")

    def test_a_write_replaces_the_file_whole(self):
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "sub" / "file.ts"
            gen.write(out, "new\n")
            self.assertEqual(out.read_text(encoding="utf-8"), "new\n")
            self.assertEqual(sorted(p.name for p in out.parent.iterdir()), ["file.ts"])


class HeaderTest(unittest.TestCase):
    def test_the_note_wraps_to_the_repository_width(self):
        lines = gen.header("//", "`run it`", "word " * 80)
        self.assertTrue(all(len(l) <= 118 for l in lines))
        self.assertTrue(all(l.startswith("//") for l in lines))
        self.assertIn("Never edit it by hand", " ".join(lines))


class NamesTest(unittest.TestCase):
    def test_names_change_case_at_underscores_and_punctuation(self):
        self.assertEqual(gen.pascal("agent_create"), "AgentCreate")
        self.assertEqual(gen.pascal("max-fetch usdc"), "MaxFetchUsdc")
        self.assertEqual(gen.camel("agent_create"), "agentCreate")

    def test_a_tool_drops_only_its_common_prefix(self):
        self.assertEqual(gen.short("unbrowse_do"), "do")
        self.assertEqual(gen.short("verify"), "verify")

    def test_a_reference_outside_the_types_is_refused(self):
        self.assertEqual(gen.ref_name({"$ref": "#/types/Route"}), "Route")
        self.assertIsNone(gen.ref_name({"type": "string"}))
        with self.assertRaises(SystemExit):
            gen.ref_name({"$ref": "https://example.com/schema"})

    def test_union_variants_are_named_by_what_tells_them_apart(self):
        a = {"type": "object", "properties": {"how": {"enum": ["called"]}}}
        b = {"type": "object", "properties": {"how": {"enum": ["browse"]}}}
        self.assertEqual(gen.variant_names("Do", [a, b]), ["DoCalled", "DoBrowse"])
        self.assertEqual(gen.variant_names("Do", [a, a]), ["Do1", "Do2"])
        self.assertEqual(gen.variant_names("Do", [a]), ["Do"])


class TypeScriptTest(unittest.TestCase):
    def test_scalars_enums_and_nulls(self):
        self.assertEqual(gen.ts_type({"type": "integer"}), "number")
        self.assertEqual(gen.ts_type({"type": ["string", "null"]}), "string | null")
        self.assertEqual(gen.ts_type({"enum": ["a", None, True]}), '"a" | null | true')
        self.assertEqual(gen.ts_type({}), "unknown")
        self.assertEqual(gen.ts_type({"$ref": "#/types/Route"}), "Route")

    def test_an_array_of_a_union_brackets_the_union(self):
        self.assertEqual(gen.ts_type({"type": "array", "items": {"type": ["string", "null"]}}), "(string | null)[]")
        self.assertEqual(gen.ts_type({"type": "array"}), "unknown[]")

    def test_objects_maps_and_empty_records(self):
        obj = {"type": "object", "properties": {"a": {"type": "string"}, "x-y": {"type": "number"}}, "required": ["a"]}
        self.assertEqual(gen.ts_type(obj), '{ a: string; "x-y"?: number }')
        self.assertEqual(gen.ts_type({"type": "object", "additionalProperties": {"type": "string"}}), "Record<string, string>")
        self.assertEqual(gen.ts_type({"type": "object", "properties": {}}), "Record<string, never>")
        self.assertEqual(gen.ts_type({"type": "object"}), "Record<string, unknown>")

    def test_a_described_field_puts_the_object_on_lines_of_its_own(self):
        obj = {"type": "object", "properties": {"a": {"type": "string", "description": "The a."}}}
        self.assertEqual(gen.ts_type(obj), "{\n  /** The a. */\n  a?: string;\n}")

    def test_an_unknown_json_type_is_refused(self):
        with self.assertRaises(SystemExit):
            gen.ts_type({"type": "tuple"})

    def test_a_command_takes_its_required_arguments_first_in_camel_case(self):
        command = {"command": "c", "input": {"type": "object", "properties": {"max_n": {"type": "integer"}, "site_name": {"type": "string"}}, "required": ["site_name"]}}
        params, sent = gen.ts_params(command)
        self.assertEqual(params, ["siteName: string", "maxN?: number"])
        self.assertEqual(sent, "{ site_name: siteName, max_n: maxN }")

    def test_an_argument_that_is_not_a_name_is_quoted_where_it_is_sent(self):
        command = {"command": "c", "input": {"type": "object", "properties": {"x-y": {"type": "string"}}}}
        self.assertEqual(gen.ts_params(command), (["xY?: string"], '{ "x-y": xY }'))

    def test_a_command_with_no_arguments_sends_none(self):
        self.assertEqual(gen.ts_params({"command": "c", "input": {"type": "object", "properties": {}}}), ([], ""))

    def test_values_are_written_with_bare_keys_where_they_are_names(self):
        self.assertEqual(gen.ts_json({"a": [1, None], "b-c": {}}), '{ a: [1, null], "b-c": {} }')


class PythonTest(unittest.TestCase):
    def py(self) -> gen.Py:
        return gen.Py({"types": {"Route": {"type": "object", "properties": {"id": {"type": "string"}}}}})

    def test_scalars_enums_and_nulls(self):
        py, refs = self.py(), set()
        self.assertEqual(py.type({"type": "number"}, "X", refs), "float")
        self.assertEqual(py.type({"type": ["integer", "null"]}, "X", refs), "Optional[int]")
        self.assertEqual(py.type({"enum": ["a", None]}, "X", refs), 'Optional[Literal["a"]]')
        self.assertEqual(py.type({"$ref": "#/types/Route"}, "X", refs), "Route")
        self.assertEqual(refs, {"Route"})

    def test_an_object_becomes_a_typeddict_with_its_required_fields_apart(self):
        py = self.py()
        name = py.type({"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a"]}, "Thing", set())
        self.assertEqual(name, "Thing")
        self.assertEqual(
            py.classes["Thing"],
            "class _ThingRequired(TypedDict):\n    a: str\n\n\nclass Thing(_ThingRequired, total=False):\n    b: int",
        )

    def test_a_field_python_cannot_name_takes_the_functional_form(self):
        py = self.py()
        py.type({"type": "object", "properties": {"from": {"type": "string"}}}, "Hop", set())
        self.assertEqual(py.classes["Hop"], "Hop = TypedDict('Hop', {'from': 'str'}, total=False)")

    def test_two_types_of_one_name_are_refused(self):
        py = self.py()
        py.claim("Twice")
        with self.assertRaises(SystemExit):
            py.claim("Twice")

    def test_a_command_leaves_out_an_optional_argument_given_as_none(self):
        command = {"command": "vault_add", "input": {"type": "object", "properties": {"site": {"type": "string"}, "from": {"type": "string"}}, "required": ["site"]}}
        params, sent = gen.py_params(command, self.py())
        self.assertEqual(params, ["site: str", "from_: Optional[str] = None"])
        self.assertEqual(sent, '_args({"site": site}, **{"from": from_})')
        compile(sent, "<sent>", "eval")

    def test_an_argument_no_parameter_can_be_named_is_refused(self):
        command = {"command": "c", "input": {"type": "object", "properties": {"x-y": {"type": "string"}}}}
        with self.assertRaises(SystemExit):
            gen.py_params(command, self.py())

    def test_literals_are_written_in_double_quotes(self):
        self.assertEqual(gen.py_lit({"a": [True, None, "x"]}), '{"a": [True, None, "x"]}')


class PluginsTest(unittest.TestCase):
    def test_a_plugin_file_without_its_list_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            yaml = Path(d) / "plugin.yaml"
            yaml.write_text("name: hermes\n", encoding="utf-8")
            with mock.patch.object(gen, "HERMES_YAML", yaml), mock.patch.object(gen, "ROOT", Path(d)):
                with self.assertRaises(SystemExit):
                    gen.hermes_yaml_file(API)

    def test_the_plugin_lists_name_every_primitive_in_order(self):
        tools = [p["tool"] for p in API["primitives"]]
        self.assertEqual(json.loads(gen.openclaw_file(API))["contracts"]["tools"], tools)
        listed = [l[4:] for l in gen.hermes_yaml_file(API).splitlines() if l.startswith("  - unbrowse_")]
        self.assertEqual(listed, tools)


if __name__ == "__main__":
    unittest.main()
