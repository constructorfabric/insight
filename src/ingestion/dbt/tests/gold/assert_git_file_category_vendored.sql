-- Data-independent contract test for the shared `git_file_category` macro:
-- representative vendored/generated paths must classify as `vendored` (so they
-- drop out of authored line-count metrics), and representative authored paths
-- must NOT. Runs against a literal fixture set so it holds on a fresh cluster
-- with no ingested data. Any mismatch fails `dbt build` (untagged -> error).
WITH fixtures AS (
    SELECT
        tupleElement(row, 1) AS path,
        tupleElement(row, 2) AS expected
    FROM (
        SELECT arrayJoin([
            ('node_modules/react/index.js', 'vendored'),
            ('app/vendor/jquery.js', 'vendored'),
            ('src/__generated__/schema.ts', 'vendored'),
            ('dist/bundle.min.js', 'vendored'),
            ('proto/user.pb.go', 'vendored'),
            ('lib/model.g.dart', 'vendored'),
            ('go.sum', 'vendored'),
            ('frontend/pnpm-lock.yaml', 'vendored'),
            ('services/.venv/lib/site-packages/foo.py', 'vendored'),
            ('api/types.d.ts', 'vendored'),
            ('package-lock.json', 'vendored'),
            ('backend/Cargo.lock', 'vendored'),
            ('src/app/main.py', 'code'),
            ('src/components/Button.tsx', 'code'),
            ('lib/vendorize.py', 'code'),
            ('src/building_blocks/x.js', 'code'),
            ('README.md', 'docs'),
            ('src/pages/intro.mdx', 'docs'),
            -- INVARIANT: a documentation extension stays docs when a test rule matches.
            ('tests/README.md', 'docs'),
            ('src/__tests__/notes.mdx', 'docs'),
            ('test/nested/guide.rst', 'docs'),
            ('tests/unit/notes.adoc', 'docs'),
            ('Tests/Readme.MD', 'docs'),
            ('tests/component.test.md', 'docs'),
            ('lib/widget.test.md', 'docs'),
            ('lib/api.spec.rst', 'docs'),
            ('src/__TESTS__/Notes.RST', 'docs'),
            ('docs/tests/README.md', 'docs'),
            ('latest/readme.md', 'docs'),
            ('mytests/readme.md', 'docs'),
            ('tests/notes.md.bak', 'test'),
            ('tests/unit/helper.py', 'test'),
            ('tests/settings.yaml', 'test'),
            ('src/widget.test.tsx', 'test'),
            ('docs/foo.test.js', 'test'),
            ('docs/tests/helper.py', 'test'),
            ('docs/notes.txt', 'docs'),
            ('docs/settings.yaml', 'docs'),
            ('node_modules/pkg/README.md', 'vendored'),
            ('config/settings.yaml', 'config'),
            ('tests/test_main.py', 'test'),
            ('pkg/user_test.go', 'test'),
            ('app/test_login.py', 'test'),
            ('app/login_test.py', 'test'),
            ('src/live_tests.rs', 'test'),
            ('src/auth/tests.rs', 'test'),
            ('src/UserTest.kt', 'test'),
            ('src/HTTPTest.java', 'test'),
            ('App/UserServiceTests.cs', 'test'),
            ('App/UserService.Tests.cs', 'test'),
            ('App/User_Tests.cs', 'test'),
            ('core/UserTestCase.java', 'test'),
            ('core/UserServiceSpec.scala', 'test'),
            ('core/UserServiceSuite.scala', 'test'),
            ('core/UserSpec.groovy', 'test'),
            ('shop/tests.py', 'test'),
            ('pkg/contest.go', 'code'),
            ('app/latest_build.py', 'code'),
            ('app/testing.py', 'code'),
            ('src/attest.rs', 'code'),
            ('src/latest.kt', 'code'),
            ('App/contest.cs', 'code'),
            ('app/contests.py', 'code'),
            ('core/PodSpec.java', 'code'),
            ('src/lib.c++', 'code'),
            ('src/App.TSX', 'code'),
            ('db/schema.sql', 'code'),
            ('data/fixture.json', 'other'),
            ('notes.txt', 'other'),
            ('Makefile', 'other'),
            ('notebooks/analysis.ipynb', 'other'),
            ('logs/app.log.1', 'other'),
            ('man/tool.9', 'other')
        ]) AS row
    )
)
SELECT
    path,
    expected,
    {{ git_file_category('path') }} AS actual
FROM fixtures
WHERE {{ git_file_category('path') }} != expected
