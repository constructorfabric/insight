"""Unit tests for the operator field-value-map loader.

Parsing, in-bundle de-duplication and the anti-join are free functions over
values, so the whole decision logic is exercised without ClickHouse; only the
statement text is asserted for the write path. The two-tenant load runs against
a real ClickHouse when INGESTION_SCRIPTS_TEST_CH_URL is set.
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.parse
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from load_field_value_map import (
    CLUSTER_SESSION_SETTINGS,
    DEFAULT_TIMEOUT,
    TSV_ESCAPES,
    Default,
    Mapping,
    MappingFileError,
    Role,
    TaskValue,
    _http_client,
    deduplicate,
    defaults_insert_statement,
    insert_statement,
    load,
    load_roles,
    main,
    parse_bundle,
    parse_defaults,
    parse_roles,
    parse_task_values,
    read_bundle,
    read_task_config,
    roles_insert_statement,
    select_missing,
    task_values_insert_statement,
)

TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
OTHER_TENANT = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d"
HEADER = "insight_tenant_id\tinsight_source_id\tdata_source\tfield\tsource_key\tdisplay_name\ttarget_value\tnote"
ROW = f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\ttask"
OTHER_ROW = f"{TENANT}\tsrc-1\tgithub\tissue_type\t10404\tDefect\tbug"
DEFAULT_ROW = f"{TENANT}\tsrc-1\tissue_type\ttask"
RESOLUTION_ROW = f"{TENANT}\tsrc-1\tjira\tresolution\t1\tFixed\tfixed"


def parse(text: str, name: str = "a.tsv") -> list[Mapping]:
    return parse_bundle([(name, text)])


def parse_default(text: str, name: str = "defaults.tsv") -> list[Default]:
    return parse_defaults([(name, text)])


class TestParsing:
    def test_business_columns_become_a_mapping(self):
        assert parse(ROW) == [Mapping(TENANT, "src-1", "jira", "issue_type", "story", "Story", "task")]

    def test_a_quoted_value_may_carry_the_delimiter(self):
        mapping = parse(f'{TENANT}\tsrc-1\tjira\tissue_type\tstory\t"Story\tor Task"\ttask\tunquoted, with a comma')[0]
        assert (mapping.display_name, mapping.note) == ("Story\tor Task", "unquoted, with a comma")

    def test_padding_around_a_value_is_dropped(self):
        line = f"  {TENANT} \t src-1\tjira\t issue_type \t story \tStory\t task "
        assert parse(line) == [Mapping(TENANT, "src-1", "jira", "issue_type", "story", "Story", "task")]

    @pytest.mark.parametrize(
        ("line", "expected"),
        [(ROW, ""), (f"{ROW}\tagreed with the operator", "agreed with the operator"), (f"{ROW}\t", "")],
        ids=["seven", "eight", "empty-note"],
    )
    def test_the_note_column_is_optional(self, line, expected):
        assert parse(line)[0].note == expected

    @pytest.mark.parametrize(
        "text",
        [
            "",
            "\n\n",
            "# just a comment\n",
            "   \n",
            f"{HEADER}\n",
            f"{HEADER}\n# trailing comment\n",
            f"# lead\n\n{HEADER}\n",
            f"{HEADER.upper()}\n",
        ],
        ids=[
            "empty",
            "blanks",
            "comment",
            "whitespace",
            "header",
            "header-then-comment",
            "comment-then-header",
            "upper-case-header",
        ],
    )
    def test_noise_lines_declare_nothing(self, text):
        assert parse(text) == []

    def test_a_header_below_the_data_is_rejected(self):
        with pytest.raises(MappingFileError, match="field 'field'"):
            parse(f"{HEADER}\n{ROW}\n{HEADER}\n")

    @pytest.mark.parametrize(
        ("line", "problem"),
        [
            (f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory", "expected 7-8 tab-separated columns, got 6"),
            (f"{ROW}\ta\tb", "expected 7-8 tab-separated columns, got 9"),
            (f"{TENANT}\t\tjira\tissue_type\tstory\tStory\ttask", "columns 2-7 are all required"),
            (f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\t", "columns 2-7 are all required"),
        ],
        ids=["too-few", "too-many", "blank-source", "blank-last-required"],
    )
    def test_a_malformed_line_names_its_file_and_line(self, line, problem):
        with pytest.raises(MappingFileError) as error:
            parse(f"# lead\n{line}\n")
        assert str(error.value) == f"a.tsv:2: {problem}"

    @pytest.mark.parametrize(
        "line",
        [f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\t\ttask", f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\ttask"],
        ids=["blank", "omitted"],
    )
    def test_a_decision_without_the_name_it_was_made_against_is_rejected(self, line):
        """`display_name` is what makes a later rename of the vendor value detectable."""
        with pytest.raises(MappingFileError):
            parse(line)

    def test_a_field_outside_the_supported_set_is_rejected_naming_the_set(self):
        expected = "field 'status' is not supported; supported fields: issue_type, resolution, status_kind"
        with pytest.raises(MappingFileError, match=expected):
            parse(f"{TENANT}\tsrc-1\tjira\tstatus\tdone\tDone\ttask")

    def test_a_resolution_decision_is_accepted(self):
        assert parse(RESOLUTION_ROW) == [Mapping(TENANT, "src-1", "jira", "resolution", "1", "Fixed", "fixed")]

    def test_a_status_kind_decision_is_accepted(self):
        assert parse(f"{TENANT}\tsrc-1\tjira\tstatus_kind\t7\tRejected\tcancelled") == [
            Mapping(TENANT, "src-1", "jira", "status_kind", "7", "Rejected", "cancelled")
        ]

    @pytest.mark.parametrize(
        ("value", "problem"),
        [
            ("resolved", "'resolved' for field 'resolution' is not one of duplicate, fixed, unknown, wontfix"),
            ("Fixed", "'Fixed' for field 'resolution'"),
        ],
        ids=["outside-the-domain", "wrong-case"],
    )
    def test_a_resolution_target_outside_the_domain_is_rejected(self, value, problem):
        with pytest.raises(MappingFileError, match=problem):
            parse(f"{TENANT}\tsrc-1\tjira\tresolution\t1\tFixed\t{value}")

    @pytest.mark.parametrize(
        ("line", "problem"),
        [
            (f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\tbugg", "'bugg' for field 'issue_type' is not one of"),
            (f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\tBug", "'Bug' for field 'issue_type' is not one of"),
            (
                f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\tdone",
                "'done' for field 'issue_type' is not one of bug, task, unknown",
            ),
        ],
        ids=["typo", "wrong-case", "outside-the-domain"],
    )
    def test_a_target_value_outside_the_field_domain_is_rejected(self, line, problem):
        with pytest.raises(MappingFileError, match=problem):
            parse(line)

    def test_every_bad_line_in_the_bundle_is_reported(self):
        with pytest.raises(MappingFileError) as error:
            parse_bundle([("a.tsv", "bad\n"), ("b.tsv", f"{ROW}\nalso bad\n")])
        assert str(error.value).splitlines() == [
            "a.tsv:1: expected 7-8 tab-separated columns, got 1",
            "b.tsv:2: expected 7-8 tab-separated columns, got 1",
        ]

    def test_one_bad_line_rejects_the_whole_bundle(self):
        with pytest.raises(MappingFileError):
            parse(f"{ROW}\nbad\n")

    def test_reads_every_tsv_in_the_directory(self, tmp_path):
        (tmp_path / "a.tsv").write_text(f"{HEADER}\n{ROW}\n")
        (tmp_path / "b.tsv").write_text(ROW.replace("\tstory\tStory\t", "\ttask\tTask\t") + "\n")
        (tmp_path / "notes.md").write_text("not a bundle file")
        mappings, defaults = read_bundle(tmp_path)
        assert [m.source_key for m in mappings] == ["story", "task"]
        assert defaults == []


class TestDeduplication:
    def test_a_key_declared_twice_keeps_the_first_decision(self):
        mappings = parse(f"{ROW}\n{ROW.replace('Story\ttask', 'Story\tunknown')}\n")
        assert [m.target_value for m in deduplicate(mappings)] == ["task"]

    def test_distinct_keys_all_survive(self):
        mappings = parse(f"{ROW}\n{OTHER_ROW}\n")
        assert len(deduplicate(mappings)) == 2


class TestAntiJoin:
    def test_a_key_with_a_stored_decision_is_not_written(self):
        mapping = parse(ROW)[0]
        assert select_missing([mapping], {mapping.key}) == []

    def test_a_key_without_a_stored_decision_is_written(self):
        mapping = parse(ROW)[0]
        assert select_missing([mapping], {(OTHER_TENANT, "src-1", "jira", "issue_type", "story")}) == [mapping]

    def test_a_stored_decision_is_matched_on_the_key_alone(self):
        """A different target_value for a stored key is still a stored decision."""
        mapping = parse(ROW.replace("Story\ttask", "Story\tunknown"))[0]
        assert select_missing([mapping], {mapping.key}) == []

    def test_duplicates_are_collapsed_before_the_anti_join(self):
        mappings = parse(f"{ROW}\n{ROW.replace('Story\ttask', 'Story\tunknown')}\n")
        assert [m.target_value for m in select_missing(mappings, set())] == ["task"]


class TestInsertStatement:
    def test_loader_owns_the_temporal_columns(self):
        sql = insert_statement(parse(f"{ROW}\tnote text"), recorded_by="gitops")
        head, _, body = sql.partition("FORMAT TSV\n")
        assert head.startswith(
            "INSERT INTO config.field_value_map (insight_tenant_id, insight_source_id, data_source, "
            "field, source_key, valid_from, recorded_at, target_value, display_name, note, recorded_by) "
        )
        assert "field, source_key, toDateTime64(0, 3), now64(3), target_value, display_name" in head
        assert head.endswith(
            "note, 'gitops' FROM input('insight_tenant_id String, insight_source_id String, "
            "data_source String, field String, source_key String, display_name String, "
            "target_value String, note String') "
        )
        assert body == f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tStory\ttask\tnote text\n"

    def test_all_rows_go_out_in_one_statement(self):
        mappings = parse(f"{ROW}\n{OTHER_ROW}\n")
        sql = insert_statement(mappings, recorded_by="gitops")
        assert sql.count("INSERT INTO") == 1
        assert sql.partition("FORMAT TSV\n")[2].count("\n") == 2

    def test_recorded_by_is_quoted_as_a_literal(self):
        sql = insert_statement(parse(ROW), recorded_by="o'brien")
        assert "'o\\'brien'" in sql


class TestDefaultsParsing:
    def test_the_four_columns_become_a_default(self):
        assert parse_default(DEFAULT_ROW) == [Default(TENANT, "src-1", "issue_type", "task")]

    @pytest.mark.parametrize(
        "text",
        ["", "# only a comment\n", "tenant_id\tinsight_source_id\tfield\tdefault_value\n"],
        ids=["empty", "comment", "header"],
    )
    def test_noise_lines_declare_nothing(self, text):
        assert parse_default(text) == []

    @pytest.mark.parametrize(
        ("line", "problem"),
        [
            (f"{TENANT}\tsrc-1\tissue_type", "expected 4 tab-separated columns, got 3"),
            (f"{DEFAULT_ROW}\textra", "expected 4 tab-separated columns, got 5"),
            (f"{TENANT}\tsrc-1\t\ttask", "columns 2-4 are all required"),
        ],
        ids=["too-few", "too-many", "blank-field"],
    )
    def test_a_malformed_line_names_its_file_and_line(self, line, problem):
        with pytest.raises(MappingFileError) as error:
            parse_default(f"# lead\n{line}\n")
        assert str(error.value) == f"defaults.tsv:2: {problem}"

    def test_a_field_outside_the_supported_set_is_rejected_naming_the_set(self):
        expected = "field 'status' is not supported; supported fields: issue_type, resolution, status_kind"
        with pytest.raises(MappingFileError, match=expected):
            parse_default(f"{TENANT}\tsrc-1\tstatus\ttask")

    def test_a_resolution_default_is_accepted(self):
        assert parse_default(f"{TENANT}\tsrc-1\tresolution\twontfix") == [
            Default(TENANT, "src-1", "resolution", "wontfix")
        ]

    @pytest.mark.parametrize(
        ("value", "problem"),
        [
            ("other", "'other' for field 'issue_type' is not one of bug, task, unknown"),
            ("Bug", "'Bug' for field 'issue_type'"),
        ],
        ids=["outside-the-domain", "wrong-case"],
    )
    def test_a_default_value_outside_the_field_domain_is_rejected(self, value, problem):
        with pytest.raises(MappingFileError, match=problem):
            parse_default(f"{TENANT}\tsrc-1\tissue_type\t{value}")


class TestDefaultsAntiJoin:
    def test_a_key_with_a_stored_decision_is_not_written(self):
        default = parse_default(DEFAULT_ROW)[0]
        assert select_missing([default], {default.key}) == []

    def test_a_key_without_a_stored_decision_is_written(self):
        default = parse_default(DEFAULT_ROW)[0]
        assert select_missing([default], {(OTHER_TENANT, "src-1", "issue_type")}) == [default]

    def test_duplicates_are_collapsed_before_the_anti_join(self):
        defaults = parse_default(f"{DEFAULT_ROW}\n{DEFAULT_ROW.replace('task', 'unknown')}\n")
        assert [d.default_value for d in select_missing(defaults, set())] == ["task"]


class TestDefaultsInsertStatement:
    def test_loader_owns_the_temporal_columns(self):
        sql = defaults_insert_statement(parse_default(DEFAULT_ROW), recorded_by="gitops")
        head, _, body = sql.partition("FORMAT TSV\n")
        assert head.startswith(
            "INSERT INTO config.field_value_defaults "
            "(insight_tenant_id, insight_source_id, field, valid_from, recorded_at, default_value, recorded_by) "
        )
        assert "toDateTime64(0, 3), now64(3)" in head
        assert head.endswith(
            "'gitops' FROM input('insight_tenant_id String, insight_source_id String, field String, default_value String') "
        )
        assert body == f"{TENANT}\tsrc-1\tissue_type\ttask\n"

    def test_all_rows_go_out_in_one_statement(self):
        defaults = parse_default(f"{DEFAULT_ROW}\n{TENANT}\tsrc-2\tissue_type\tunknown\n")
        sql = defaults_insert_statement(defaults, recorded_by="gitops")
        assert sql.count("INSERT INTO") == 1
        assert sql.partition("FORMAT TSV\n")[2].count("\n") == 2


class TestBundleRouting:
    """`defaults.tsv` feeds the defaults table; every other `*.tsv` feeds the map."""

    def test_defaults_tsv_routes_to_the_defaults_table(self, tmp_path):
        (tmp_path / "a.tsv").write_text(f"{ROW}\n")
        (tmp_path / "defaults.tsv").write_text(f"{DEFAULT_ROW}\n")
        mappings, defaults = read_bundle(tmp_path)
        assert [m.source_key for m in mappings] == ["story"]
        assert defaults == [Default(TENANT, "src-1", "issue_type", "task")]

    def test_a_defaults_line_is_never_parsed_as_a_mapping(self, tmp_path):
        (tmp_path / "defaults.tsv").write_text(f"{DEFAULT_ROW}\n")
        mappings, defaults = read_bundle(tmp_path)
        assert mappings == []
        assert len(defaults) == 1

    def test_bad_lines_in_both_files_are_all_reported(self, tmp_path):
        (tmp_path / "a.tsv").write_text("bad\n")
        (tmp_path / "defaults.tsv").write_text("also bad\n")
        with pytest.raises(MappingFileError) as error:
            read_bundle(tmp_path)
        assert str(error.value).splitlines() == [
            "a.tsv:1: expected 7-8 tab-separated columns, got 1",
            "defaults.tsv:1: expected 4 tab-separated columns, got 1",
        ]


UNESCAPE = {"\\": "\\", "b": "\b", "f": "\f", "r": "\r", "n": "\n", "t": "\t", "0": "\0", "'": "'"}


def unescape(field: str) -> str:
    """Decode ClickHouse TabSeparated escapes — the reader side of the wire."""
    out: list[str] = []
    escaped = False
    for char in field:
        if escaped:
            out.append(UNESCAPE[char])
            escaped = False
        elif char == "\\":
            escaped = True
        else:
            out.append(char)
    assert not escaped
    return "".join(out)


class TestTsvEscaping:
    """A parsed value may hold a tab, a newline or a backslash; the wire may not."""

    @pytest.mark.parametrize(
        "value",
        ["Done\tand dusted", "Done\nand dusted", "Done\rand dusted", "Done\\and dusted", "back\\\\slash", "plain"],
        ids=["tab", "newline", "carriage-return", "backslash", "double-backslash", "plain"],
    )
    @pytest.mark.parametrize("column", ["display_name", "note"], ids=["display_name", "note"])
    def test_a_delimiter_inside_a_value_round_trips(self, value, column):
        mapping = Mapping(TENANT, "src-1", "jira", "issue_type", "story", "Story", "task", "")
        mapping = Mapping(*[value if field == column else getattr(mapping, field) for field in mapping.__annotations__])
        body = insert_statement([mapping], recorded_by="gitops").partition("FORMAT TSV\n")[2]

        assert body.count("\n") == 1, "the value must not open a second row"
        fields = body.rstrip("\n").split("\t")
        assert len(fields) == 8, "the value must not open a second column"
        assert [unescape(field) for field in fields] == [
            TENANT,
            "src-1",
            "jira",
            "issue_type",
            "story",
            value if column == "display_name" else "Story",
            "task",
            value if column == "note" else "",
        ]

    def test_a_quoted_tab_from_the_bundle_reaches_the_wire_escaped(self):
        mapping = parse(f'{TENANT}\tsrc-1\tjira\tissue_type\tstory\t"Done\tand dusted"\ttask')[0]
        body = insert_statement([mapping], recorded_by="gitops").partition("FORMAT TSV\n")[2]
        assert body == f"{TENANT}\tsrc-1\tjira\tissue_type\tstory\tDone\\tand dusted\ttask\t\n"

    def test_every_row_still_ends_on_its_own_line(self):
        mappings = [
            Mapping(TENANT, "src-1", "jira", "issue_type", "story", "A\nB", "task"),
            Mapping(TENANT, "src-1", "jira", "issue_type", "bug", "C\tD", "bug"),
        ]
        body = insert_statement(mappings, recorded_by="gitops").partition("FORMAT TSV\n")[2]
        assert body.count("\n") == 2


STORED_KEYS = [
    ("apostrophe", "Won't Do"),
    ("backslash", "Won\\Do"),
    ("tab", "Won\tDo"),
    ("newline", "Won\nDo"),
    ("carriage-return", "Won\rDo"),
    ("backspace", "Won\bDo"),
    ("form-feed", "Won\fDo"),
    ("nul", "Won\0Do"),
    ("backslash-then-apostrophe", "Won\\'t Do"),
    ("line-separator", "Won\u2028Do"),
    ("paragraph-separator", "Won\u2029Do"),
    ("next-line", "Won\u0085Do"),
    ("vertical-tab", "Won\vDo"),
    ("file-separator", "Won\x1cDo"),
    ("group-separator", "Won\x1dDo"),
    ("record-separator", "Won\x1eDo"),
]


def json_compact_row(values: list[object]) -> str:
    return json.dumps(values, ensure_ascii=False) + "\n"


class TestHttpJsonRead:
    """fetch_rows reads JSONCompactEachRow, so a stored key arrives as the bundle wrote it."""

    @pytest.fixture(autouse=True)
    def _credentials(self, monkeypatch):
        monkeypatch.setenv("CLICKHOUSE_URL", "http://ch:8123")
        monkeypatch.setenv("CLICKHOUSE_USER", "insight")
        monkeypatch.setenv("CLICKHOUSE_PASSWORD", "secret")
        monkeypatch.delenv("CLICKHOUSE_CLUSTER_MODE", raising=False)

    @staticmethod
    def _client(stored_key: str, written: list[str], seen: list[str] | None = None):
        class Response:
            def __init__(self, body: bytes):
                self._body = body

            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self):
                return self._body

        def urlopen(request, timeout=None):
            sql = request.data.decode("utf-8")
            if seen is not None:
                seen.append(sql)
            if sql.startswith("INSERT"):
                written.append(sql)
                return Response(b"")
            if "system.tables" in sql:
                return Response(b"[1]\n")
            row = json_compact_row([TENANT, "src-1", "jira", "resolution", stored_key])
            return Response(row.encode("utf-8"))

        return _http_client(urlopen=urlopen)

    def test_fetch_rows_asks_clickhouse_for_json_compact_each_row(self):
        seen: list[str] = []
        _, fetch_rows = self._client("Won't Do", [], seen)
        fetch_rows("SELECT 1")
        assert seen == ["SELECT 1 FORMAT JSONCompactEachRow"]

    def test_table_exists_reads_the_json_count_as_text(self):
        written: list[str] = []
        seen: list[str] = []
        execute, fetch_rows = self._client("Won't Do", written, seen)
        exists = fetch_rows("SELECT count() FROM system.tables WHERE database = 'config' AND name = 'field_value_map'")
        stored = Mapping(TENANT, "src-1", "jira", "resolution", "Won't Do", "Won't Do", "wontfix")
        missing = Mapping(TENANT, "src-1", "jira", "resolution", "Fixed", "Fixed", "fixed")
        inserted = load([stored, missing], recorded_by="gitops", execute=execute, fetch_rows=fetch_rows)
        assert exists == [["1"]], f"the existence query must return the count as text, got {exists!r}"
        assert any("FROM config.field_value_map" in sql for sql in seen), "the stored-key query must run"
        assert inserted == 1, f"only the unstored key must be written, inserted {inserted}"
        assert len(written) == 1
        assert "\tFixed\t" in written[0]
        assert "Won't Do" not in written[0] and "Won\\'t Do" not in written[0]

    @pytest.mark.parametrize("stored_key", [key for _, key in STORED_KEYS], ids=[name for name, _ in STORED_KEYS])
    def test_a_stored_decision_whose_key_holds_a_special_character_is_not_written_again(self, stored_key):
        written: list[str] = []
        seen: list[str] = []
        execute, fetch_rows = self._client(stored_key, written, seen)
        stored = fetch_rows(
            "SELECT DISTINCT insight_tenant_id, insight_source_id, data_source, field, source_key "
            "FROM config.field_value_map"
        )
        mapping = Mapping(TENANT, "src-1", "jira", "resolution", stored_key, "Display", "wontfix")
        missing = Mapping(TENANT, "src-1", "jira", "resolution", "Fixed", "Fixed", "fixed")
        inserted = load([mapping, missing], recorded_by="gitops", execute=execute, fetch_rows=fetch_rows)
        assert stored == [[TENANT, "src-1", "jira", "resolution", stored_key]], (
            f"should keep {stored_key!r} in one row, got {stored!r}"
        )
        assert any("FROM config.field_value_map" in sql for sql in seen), "the stored-key query must run"
        assert inserted == 1, f"should write only the unstored key beside {stored_key!r}, inserted {inserted}"
        assert len(written) == 1
        assert "\tFixed\t" in written[0]
        assert f"\t{stored_key.translate(TSV_ESCAPES)}\t" not in written[0], (
            f"the INSERT must not rewrite {stored_key!r}"
        )


class TestHttpTopology:
    """The anti-join reads the stored keys back through whichever replica answers,
    so on a cluster every request carries a quorum on the write and sequential
    consistency on the read; a single node sends the request it always has."""

    @pytest.fixture(autouse=True)
    def _credentials(self, monkeypatch):
        monkeypatch.setenv("CLICKHOUSE_URL", "http://ch:8123")
        monkeypatch.setenv("CLICKHOUSE_USER", "insight")
        monkeypatch.setenv("CLICKHOUSE_PASSWORD", "secret")
        monkeypatch.delenv("CLICKHOUSE_CLUSTER_MODE", raising=False)

    @staticmethod
    def _recorder(seen):
        class Response:
            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self):
                return b""

        def urlopen(request, timeout=None):
            seen.append(request.full_url)
            return Response()

        return urlopen

    @staticmethod
    def _settings(url: str) -> dict[str, str]:
        return {name: values[0] for name, values in urllib.parse.parse_qs(urllib.parse.urlparse(url).query).items()}

    @pytest.mark.parametrize("flag", ["true", "True", " yes ", "1", "on"])
    def test_every_request_on_a_cluster_carries_the_session(self, monkeypatch, flag):
        monkeypatch.setenv("CLICKHOUSE_CLUSTER_MODE", flag)
        seen: list[str] = []
        execute, fetch_rows = _http_client(urlopen=self._recorder(seen))
        execute("INSERT INTO config.field_value_map VALUES ('x')")
        fetch_rows("SELECT 1")
        assert [self._settings(url) for url in seen] == [CLUSTER_SESSION_SETTINGS] * 2, f"flag {flag!r}"

    @pytest.mark.parametrize("flag", [None, "false", "", "0", "off"])
    def test_a_single_node_gets_the_bare_request(self, monkeypatch, flag):
        if flag is not None:
            monkeypatch.setenv("CLICKHOUSE_CLUSTER_MODE", flag)
        seen: list[str] = []
        execute, _ = _http_client(urlopen=self._recorder(seen))
        execute("SELECT 1")
        assert seen == ["http://ch:8123/"], f"flag {flag!r}"


class TestHttpTimeout:
    """The loader is a post-upgrade hook; a stalled endpoint must fail it, not hang it."""

    @pytest.fixture(autouse=True)
    def _credentials(self, monkeypatch):
        monkeypatch.setenv("CLICKHOUSE_URL", "http://ch:8123")
        monkeypatch.setenv("CLICKHOUSE_USER", "insight")
        monkeypatch.setenv("CLICKHOUSE_PASSWORD", "secret")
        monkeypatch.delenv("FIELD_VALUE_MAP_TIMEOUT", raising=False)

    @staticmethod
    def _recorder(seen):
        class Response:
            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self):
                return b""

        def urlopen(_request, timeout=None):
            seen.append(timeout)
            return Response()

        return urlopen

    def test_every_request_carries_the_default_timeout(self):
        seen: list[float] = []
        execute, fetch_rows = _http_client(urlopen=self._recorder(seen))
        execute("SELECT 1")
        fetch_rows("SELECT 1")
        assert seen == [DEFAULT_TIMEOUT, DEFAULT_TIMEOUT]

    def test_the_env_var_overrides_it(self, monkeypatch):
        monkeypatch.setenv("FIELD_VALUE_MAP_TIMEOUT", "2.5")
        seen: list[float] = []
        execute, _ = _http_client(urlopen=self._recorder(seen))
        execute("SELECT 1")
        assert seen == [2.5]

    @pytest.mark.parametrize("raw", ["soon", "0", "-1"], ids=["not-a-number", "zero", "negative"])
    def test_a_bad_timeout_is_rejected_before_any_request(self, monkeypatch, raw):
        monkeypatch.setenv("FIELD_VALUE_MAP_TIMEOUT", raw)
        with pytest.raises(SystemExit, match="FIELD_VALUE_MAP_TIMEOUT"):
            _http_client(urlopen=self._recorder([]))

    @pytest.mark.parametrize(
        "error", [TimeoutError(), urllib.error.URLError(TimeoutError())], ids=["read-timeout", "connect-timeout"]
    )
    def test_a_timeout_is_reported_as_one(self, error):
        def urlopen(_request, timeout=None):
            raise error

        execute, _ = _http_client(urlopen=urlopen)
        with pytest.raises(SystemExit, match=r"did not answer within 30.0s \(http://ch:8123/\)"):
            execute("SELECT 1")

    def test_any_other_transport_error_still_surfaces(self):
        def urlopen(_request, timeout=None):
            raise urllib.error.URLError("connection refused")

        execute, _ = _http_client(urlopen=urlopen)
        with pytest.raises(urllib.error.URLError):
            execute("SELECT 1")


ROLE_ROW = f"{TENANT}\tsrc-1\tyoutrack\t92-9\testimate\t0\tminutes\t60"
VALUE_ROW = f"{TENANT}\tsrc-1\tyoutrack\t92-2\t97-1\tIn Progress\tin_progress"


class TestTaskConfig:
    """`roles.tsv` feeds config.task_field_roles, `task-values.tsv` config.task_value_map."""

    def test_a_role_line_becomes_a_binding(self):
        assert parse_roles([("roles.tsv", f"{ROLE_ROW}\tminutes, not seconds\n")]) == [
            Role(TENANT, "src-1", "youtrack", "92-9", "estimate", "0", "minutes", "60", "minutes, not seconds")
        ]

    def test_a_value_line_becomes_a_decision(self):
        assert parse_task_values([("task-values.tsv", f"{VALUE_ROW}\n")]) == [
            TaskValue(TENANT, "src-1", "youtrack", "92-2", "97-1", "In Progress", "in_progress")
        ]

    @pytest.mark.parametrize(
        ("line", "problem"),
        [
            (ROLE_ROW.replace("estimate", "estimation"), "role 'estimation' is not one of"),
            (ROLE_ROW.replace("\t0\t", "\tfirst\t"), "precedence 'first' is not an integer 0-255"),
            (ROLE_ROW.replace("minutes", "weeks"), "value_unit 'weeks' is not one of"),
            (ROLE_ROW.replace("\t60", "\t0"), "unit_multiplier '0' is not a positive number"),
            (f"{TENANT}\tsrc-1\tyoutrack\t92-9\testimate", "expected 8-9 tab-separated columns, got 5"),
        ],
        ids=["role", "precedence", "unit", "multiplier", "width"],
    )
    def test_a_role_a_consumer_cannot_read_is_rejected(self, line, problem):
        with pytest.raises(MappingFileError, match=problem):
            parse_roles([("roles.tsv", f"{line}\n")])

    @pytest.mark.parametrize(
        ("line", "problem"),
        [
            (VALUE_ROW.replace("in_progress", "closed"), "canonical_value 'closed' is not one of"),
            (VALUE_ROW.replace("In Progress", ""), "columns 2-7 are all required"),
        ],
        ids=["category", "display"],
    )
    def test_a_value_outside_the_status_categories_is_rejected(self, line, problem):
        with pytest.raises(MappingFileError, match=problem):
            parse_task_values([("task-values.tsv", f"{line}\n")])

    def test_the_reserved_files_never_reach_the_value_map(self, tmp_path):
        (tmp_path / "a.tsv").write_text(f"{ROW}\n")
        (tmp_path / "roles.tsv").write_text(f"{ROLE_ROW}\n")
        (tmp_path / "task-values.tsv").write_text(f"{VALUE_ROW}\n")
        mappings, defaults = read_bundle(tmp_path)
        roles, values = read_task_config(tmp_path)
        assert [m.source_key for m in mappings] == ["story"]
        assert defaults == []
        assert [r.field_id for r in roles] == ["92-9"]
        assert [v.value_id for v in values] == ["97-1"]

    def test_a_bundle_without_task_config_reads_as_empty(self, tmp_path):
        (tmp_path / "a.tsv").write_text(f"{ROW}\n")
        assert read_task_config(tmp_path) == ([], [])

    def test_a_bound_field_is_never_rebound(self):
        """Insert-only: a field with any stored binding, retracted or not, is an operator decision."""
        roles = parse_roles([("roles.tsv", f"{ROLE_ROW}\n{ROLE_ROW.replace('92-9', '92-10')}\n")])
        executed: list[str] = []

        def fetch_rows(sql: str) -> list[list[str]]:
            return [["1"]] if "system.tables" in sql else [[TENANT, "src-1", "youtrack", "92-9"]]

        assert load_roles(roles, recorded_by="gitops", execute=executed.append, fetch_rows=fetch_rows) == 1
        assert executed[0].count("\t92-10\t") == 1 and "\t92-9\t" not in executed[0]

    def test_the_statements_stamp_the_loader_columns(self):
        roles_sql = roles_insert_statement(parse_roles([("roles.tsv", f"{ROLE_ROW}\n")]), recorded_by="gitops")
        values_sql = task_values_insert_statement(
            parse_task_values([("task-values.tsv", f"{VALUE_ROW}\n")]), recorded_by="gitops"
        )
        assert "INSERT INTO config.task_field_roles" in roles_sql
        assert "toUInt8(precedence)" in roles_sql and "toFloat64(unit_multiplier)" in roles_sql
        assert "INSERT INTO config.task_value_map" in values_sql
        for sql in (roles_sql, values_sql):
            assert "toDateTime64(0, 3), now64(3)" in sql and "'gitops'" in sql


class TestBundleTenant:
    @pytest.mark.parametrize("tenant", ["", "example-main-legacy", TENANT.upper(), TENANT[:-1]])
    @pytest.mark.parametrize(
        ("parser", "row"),
        [(parse_bundle, ROW), (parse_defaults, DEFAULT_ROW), (parse_roles, ROLE_ROW), (parse_task_values, VALUE_ROW)],
        ids=["map", "defaults", "roles", "task-values"],
    )
    def test_a_row_without_a_lowercase_uuid_tenant_is_refused(self, parser, row, tenant):
        with pytest.raises(MappingFileError, match=r"a\.tsv:1: insight_tenant_id .* is not a lowercase UUID"):
            parser([("a.tsv", row.replace(TENANT, tenant, 1))])

    def test_main_writes_each_row_under_its_own_tenant(self, monkeypatch, tmp_path):
        (tmp_path / "jira.tsv").write_text(f"{ROW}\n{ROW.replace(TENANT, OTHER_TENANT)}\n")
        monkeypatch.setenv("FIELD_VALUE_MAP_DIR", str(tmp_path))
        sent: list[str] = []
        monkeypatch.setattr(
            "load_field_value_map._http_client",
            lambda: (sent.append, lambda sql: [["1"]] if "system.tables" in sql else []),
        )

        assert main() == 0
        body = sent[0].partition("FORMAT TSV\n")[2]
        assert [line.split("\t")[0] for line in body.splitlines()] == [TENANT, OTHER_TENANT]


LIVE_CH_URL = os.environ.get("INGESTION_SCRIPTS_TEST_CH_URL")


@pytest.mark.skipif(not LIVE_CH_URL, reason="INGESTION_SCRIPTS_TEST_CH_URL is not set")
class TestTwoTenantsLive:
    """One tenant's bundle never touches another tenant's rows, against a real ClickHouse."""

    @pytest.fixture
    def client(self, monkeypatch):
        monkeypatch.setenv("CLICKHOUSE_URL", LIVE_CH_URL)
        monkeypatch.setenv("CLICKHOUSE_USER", os.environ.get("INGESTION_SCRIPTS_TEST_CH_USER", "default"))
        monkeypatch.setenv("CLICKHOUSE_PASSWORD", os.environ.get("INGESTION_SCRIPTS_TEST_CH_PASSWORD", ""))
        monkeypatch.delenv("CLICKHOUSE_CLUSTER_MODE", raising=False)
        execute, fetch_rows = _http_client()
        execute("CREATE DATABASE IF NOT EXISTS config")
        execute("DROP TABLE IF EXISTS config.task_value_map SYNC")
        execute(
            "CREATE TABLE config.task_value_map (insight_tenant_id String, insight_source_id String, "
            "data_source String, field_id String, value_id String, valid_from DateTime64(3), "
            "recorded_at DateTime64(3), canonical_value String, value_display String, is_deleted UInt8 DEFAULT 0, "
            "note String, recorded_by String) ENGINE = MergeTree ORDER BY tuple()"
        )
        yield execute, fetch_rows
        execute("DROP TABLE IF EXISTS config.task_value_map SYNC")

    def test_loading_tenant_b_leaves_tenant_a_unchanged(self, client, monkeypatch, tmp_path):
        _, fetch_rows = client
        rows_sql = (
            "SELECT insight_tenant_id, value_id, canonical_value, recorded_at FROM config.task_value_map "
            "ORDER BY insight_tenant_id, value_id"
        )
        monkeypatch.setenv("FIELD_VALUE_MAP_DIR", str(tmp_path))
        bundle = tmp_path / "task-values.tsv"

        bundle.write_text(f"{VALUE_ROW}\n")
        assert main() == 0
        tenant_a = fetch_rows(rows_sql)
        assert [row[:3] for row in tenant_a] == [[TENANT, "97-1", "in_progress"]]

        other = VALUE_ROW.replace(TENANT, OTHER_TENANT).replace("In Progress\tin_progress", "Done\tdone")
        bundle.write_text(f"{other}\n{other.replace('97-1', '97-2')}\n")
        assert main() == 0

        stored = fetch_rows(rows_sql)
        assert [row for row in stored if row[0] == TENANT] == tenant_a
        assert [row[:3] for row in stored if row[0] == OTHER_TENANT] == [
            [OTHER_TENANT, "97-1", "done"],
            [OTHER_TENANT, "97-2", "done"],
        ]

    def test_a_reload_of_escaped_and_line_separator_keys_adds_no_row(self, client, monkeypatch, tmp_path):
        execute, fetch_rows = client
        execute("DROP TABLE IF EXISTS config.field_value_map SYNC")
        execute(
            "CREATE TABLE config.field_value_map (insight_tenant_id String, insight_source_id String, "
            "data_source String, field String, source_key String, valid_from DateTime64(3), "
            "recorded_at DateTime64(3), target_value String, display_name String, is_deleted UInt8 DEFAULT 0, "
            "note String, recorded_by String) ENGINE = MergeTree ORDER BY tuple()"
        )
        monkeypatch.setenv("FIELD_VALUE_MAP_DIR", str(tmp_path))
        keys = ["Won't Do", "Won\\Do", "Won\u2028Do"]
        bundle = "\n".join(f"{TENANT}\tsrc-1\tjira\tresolution\t{key}\tDisplay\twontfix" for key in keys) + "\n"
        (tmp_path / "jira.tsv").write_text(bundle)

        assert main() == 0
        first = fetch_rows("SELECT count() FROM config.field_value_map")
        assert first == [["3"]], f"the first load must write the three keys, got {first!r}"

        assert main() == 0
        second = fetch_rows("SELECT count() FROM config.field_value_map")
        stored = fetch_rows("SELECT source_key FROM config.field_value_map ORDER BY source_key")
        execute("DROP TABLE IF EXISTS config.field_value_map SYNC")
        assert second == first, f"the second load must add no row, count went from {first!r} to {second!r}"
        assert [row[0] for row in stored] == sorted(keys)
