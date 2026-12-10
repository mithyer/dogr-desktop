#!/usr/bin/env python3
"""Tests for the pure parts of tools/check-core-update.py (no network, no git, no processes).

Run: python3 tools/test-check-core-update.py
"""
import importlib.util
import unittest
from pathlib import Path

# The script has a hyphen in its name, so it is loaded by path.
_PATH = Path(__file__).resolve().parent / "check-core-update.py"
_SPEC = importlib.util.spec_from_file_location("check_core_update", _PATH)
core = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(core)


def doc(methods, schemas=None):
    """A small OpenRPC document with the given methods and component schemas."""
    return {"methods": methods, "components": {"schemas": schemas or {}}}


class Versions(unittest.TestCase):
    def test_versions_are_read_in_every_form(self):
        self.assertEqual(core.parse_version("0.1.23"), (0, 1, 23))
        self.assertEqual(core.parse_version("hc 0.1.23\n"), (0, 1, 23))
        self.assertEqual(core.parse_version("v0.2"), (0, 2, 0))
        self.assertEqual(core.parse_version("0.1.24-rc1"), (0, 1, 24))

    def test_versions_compare_as_numbers_not_text(self):
        self.assertGreater(core.parse_version("0.1.10"), core.parse_version("0.1.9"))

    def test_the_generation_is_read_from_rust(self):
        self.assertEqual(core.read_generation("pub const GENERATION: u64 = 1;"), 1)
        self.assertIsNone(core.read_generation("nothing here"))


class Recommended(unittest.TestCase):
    """The herdr-core entry of the library's `TESTED` table is the one place the recommended version lives."""

    TABLE = (
        "pub const TESTED: [Tested; 2] = [\n"
        "    Tested {\n        kind: BackendKind::Herdr,\n        version: \"0.1.23\",\n        generation: Some(1),\n"
        "        revision: None,\n    },\n"
        "    Tested {\n        kind: BackendKind::Rex,\n        version: \"1.0.1\",\n        generation: None,\n"
        "        revision: Some(REX_API_REVISION),\n    },\n];\n"
    )

    def test_the_herdr_version_is_read_and_not_the_rex_one(self):
        self.assertEqual(core.read_recommended(self.TABLE), "0.1.23")
        self.assertIsNone(core.read_recommended("nothing here"))

    def test_only_the_herdr_entry_is_moved(self):
        moved = core.with_recommended(self.TABLE, "0.1.24")
        self.assertEqual(core.read_recommended(moved), "0.1.24")
        self.assertIn('version: "1.0.1"', moved)
        self.assertEqual(moved.count("0.1.24"), 1)
        self.assertIsNone(core.with_recommended("nothing here", "0.1.24"))

    def test_the_real_table_can_be_read_when_the_submodule_is_there(self):
        if core.TESTED_RS.is_file():
            self.assertRegex(core.read_recommended(core.TESTED_RS.read_text(encoding="utf-8")), r"^\d+\.\d+\.\d+$")


class Changelog(unittest.TestCase):
    TEXT = (
        "# Changelog\n"
        "## [0.1.24]\n- Breaking: `hc ls` output changed\n"
        "## [0.1.23]\n- `hc ls --table` prints a table\n- A small fix\n"
        "## [0.1.22]\n- Older\n"
    )

    def test_only_the_sections_between_the_versions_are_taken(self):
        sections = core.changelog_sections(self.TEXT, "0.1.22", "0.1.23")
        self.assertEqual([v for v, _ in sections], ["0.1.23"])
        both = core.changelog_sections(self.TEXT, "0.1.22", "0.1.24")
        self.assertEqual([v for v, _ in both], ["0.1.24", "0.1.23"])

    def test_risky_lines_are_the_bullets_with_a_keyword(self):
        sections = core.changelog_sections(self.TEXT, "0.1.22", "0.1.24")
        found = core.risky_lines(sections)
        self.assertEqual([v for v, _ in found], ["0.1.24"])
        self.assertTrue(found[0][1].startswith("- Breaking"))


class Methods(unittest.TestCase):
    SCHEMAS = {"Pane": {"type": "object", "description": "a pane", "properties": {"id": {"type": "string"}}}}

    def method(self, name, ref="Pane", text="old"):
        return {
            "name": name,
            "description": text,
            "params": [{"name": "p", "description": text, "schema": {"$ref": f"#/components/schemas/{ref}"}}],
            "result": {"name": "r", "schema": {"type": "null"}},
        }

    def test_a_changed_description_is_not_a_change(self):
        old = doc([self.method("terminal.list", text="a")], self.SCHEMAS)
        new = doc([self.method("terminal.list", text="b")], self.SCHEMAS)
        self.assertEqual(core.compare_methods(old, new, ["terminal.list"]), ([], [], [], [], []))

    def test_a_change_inside_a_referenced_schema_is_found(self):
        changed = {"Pane": {"type": "object", "properties": {"id": {"type": "integer"}}}}
        old = doc([self.method("terminal.list")], self.SCHEMAS)
        new = doc([self.method("terminal.list")], changed)
        gone_used, changed_used, *_ = core.compare_methods(old, new, ["terminal.list"])
        self.assertEqual((gone_used, changed_used), ([], ["terminal.list"]))

    def test_a_method_the_app_uses_that_is_gone_is_found(self):
        old = doc([self.method("terminal.list"), self.method("terminal.get")], self.SCHEMAS)
        new = doc([self.method("terminal.get")], self.SCHEMAS)
        gone_used, _, added, gone, _ = core.compare_methods(old, new, ["terminal.list"])
        self.assertEqual((gone_used, added, gone), (["terminal.list"], [], ["terminal.list"]))

    def test_changes_in_methods_the_app_does_not_use_are_only_listed(self):
        old = doc([self.method("file.read")], self.SCHEMAS)
        new = doc([self.method("file.read", ref="Missing"), self.method("file.new")], self.SCHEMAS)
        result = core.compare_methods(old, new, ["terminal.list"])
        self.assertEqual(result, ([], [], ["file.new"], [], ["file.read"]))

    def test_a_reference_that_leads_back_to_itself_ends(self):
        schemas = {"Node": {"properties": {"next": {"$ref": "#/components/schemas/Node"}}}}
        out = core.normalize({"$ref": "#/components/schemas/Node"}, schemas)
        self.assertEqual(out["properties"]["next"], {"$cycle": "Node"})

    def test_only_names_that_are_methods_count_as_used(self):
        sources = {"a.rs": 'call("terminal.list"); label("herdr.space"); call("machine.exec")'}
        known = {"terminal.list", "machine.exec", "file.read"}
        self.assertEqual(core.used_methods(sources, known), ["machine.exec", "terminal.list"])


class Texts(unittest.TestCase):
    MANUAL = "# Manual\n## hc connect\nline a\n## hc update\nline b\nline c\n## hc wait\nline d\n"

    def test_a_section_stops_at_the_next_heading(self):
        self.assertEqual(core.markdown_section(self.MANUAL, "hc update"), "## hc update\nline b\nline c")
        self.assertEqual(core.markdown_section(self.MANUAL, "hc nothing"), "")

    def test_equal_texts_give_no_diff_and_a_pass(self):
        self.assertEqual(core.text_diff("a\nb", "a\nb", "x"), [])
        result = core.compare_texts("wire", "same", "changed", [("x", "a", "a")])
        self.assertEqual((result.status, result.detail), ("PASS", []))

    def test_a_different_text_needs_a_review(self):
        result = core.compare_texts("wire", "same", "changed", [("x", "a", "b")])
        self.assertEqual(result.status, "REVIEW")
        self.assertTrue(any(line.startswith("+b") for line in result.detail))

    def test_a_missing_file_counts_as_empty(self):
        self.assertEqual(core.compare_texts("wire", "same", "changed", [("x", None, None)]).status, "PASS")

    def test_a_long_diff_is_cut(self):
        lines = core.text_diff("", "\n".join(str(n) for n in range(100)), "x", limit=10)
        self.assertEqual(len(lines), 11)
        self.assertTrue(lines[-1].startswith("..."))

    def test_constants_are_the_pub_const_lines(self):
        text = "use x;\npub const HEADER: usize = 9;\nconst PRIVATE: u8 = 1;\npub const DATA: u8 = 0;\n"
        self.assertEqual(core.rust_constants(text), ["pub const HEADER: usize = 9;", "pub const DATA: u8 = 0;"])


class Verdict(unittest.TestCase):
    def results(self, *statuses):
        return [core.Result(s, "x", "y") for s in statuses]

    def test_all_good_is_zero(self):
        self.assertEqual(core.verdict(self.results("PASS", "INFO", "SKIP"), False), 0)

    def test_a_fail_is_one_even_when_reviews_are_accepted(self):
        self.assertEqual(core.verdict(self.results("PASS", "FAIL", "REVIEW"), True), 1)

    def test_a_review_needs_to_be_accepted(self):
        self.assertEqual(core.verdict(self.results("PASS", "REVIEW"), False), 2)
        self.assertEqual(core.verdict(self.results("PASS", "REVIEW"), True), 0)


class Platform(unittest.TestCase):
    def test_the_host_target_looks_like_os_dash_cpu(self):
        target = core.host_target()
        self.assertTrue(target is None or "-" in target)


if __name__ == "__main__":
    unittest.main()
