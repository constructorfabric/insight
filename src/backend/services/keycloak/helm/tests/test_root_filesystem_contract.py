from __future__ import annotations

from theme_harness import SUBCHART, SUBCHART_BASE, keycloak_pod, one, render

QUARKUS_PATH = "/opt/keycloak/lib/quarkus"
SERVER_WRITABLE_PATHS = ("/opt/keycloak/data", "/tmp")
BUILD_OPTIONS = ("KC_DB", "KC_HEALTH_ENABLED")


def _env(container: dict) -> dict[str, str]:
    return {item["name"]: item.get("value") for item in container.get("env", [])}


def test_server_loads_quarkus_bytecode_from_a_read_only_volume() -> None:
    pod = keycloak_pod(render(SUBCHART, *SUBCHART_BASE))
    (container,) = pod["spec"]["containers"]
    assert container["securityContext"]["readOnlyRootFilesystem"] is True
    assert container["args"][:2] == ["start", "--optimized"]
    assert "--http-relative-path=/kc" in container["args"]

    mounts = {mount["mountPath"]: mount for mount in container["volumeMounts"]}
    assert mounts[QUARKUS_PATH]["readOnly"] is True, "the server must not write bytecode"
    for path in SERVER_WRITABLE_PATHS:
        assert path in mounts, f"should mount a writable path: {path}"
        assert mounts[path].get("readOnly") is not True, f"should stay writable: {path}"
        volume = next(item for item in pod["spec"]["volumes"] if item["name"] == mounts[path]["name"])
        assert "emptyDir" in volume, f"should use an empty volume: {path}"

    prepare, build = pod["spec"]["initContainers"]
    assert prepare["name"] == "prepare-quarkus"
    assert build["name"] == "build-quarkus"
    for init in (prepare, build):
        assert init["securityContext"]["readOnlyRootFilesystem"] is True

    assert QUARKUS_PATH not in {mount["mountPath"] for mount in prepare["volumeMounts"]}
    assert "/opt/keycloak/lib/quarkus/." in prepare["command"]
    preserve = [arg for arg in prepare["command"] if arg in ("-a", "-p") or arg.startswith("--preserve")]
    assert not preserve, f"cp cannot set times on the root-owned emptyDir: {preserve}"

    build_mounts = {mount["mountPath"]: mount for mount in build["volumeMounts"]}
    assert build_mounts[QUARKUS_PATH].get("readOnly") is not True
    assert build["args"][0] == "build"
    assert "--http-relative-path=/kc" in build["args"]
    assert build_mounts[QUARKUS_PATH]["name"] == mounts[QUARKUS_PATH]["name"]

    server_env = _env(container)
    build_env = _env(build)
    for name in BUILD_OPTIONS:
        assert build_env[name] == server_env[name], f"build option drifted: {name}"


def test_upgrade_stops_the_old_server_before_the_new_one_starts() -> None:
    deployment = one(render(SUBCHART, *SUBCHART_BASE), "Deployment", "keycloak")
    assert deployment["spec"]["strategy"] == {"type": "Recreate"}
