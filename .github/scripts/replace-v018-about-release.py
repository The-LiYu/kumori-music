"""One authorized update of the existing v0.1.8 release, with guarded rollback."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import time


REPO = "TheFlyFly/kumori-music"
TAG = "v0.1.8"
REPO_API = f"repos/{REPO}"
REF = f"refs/tags/{TAG}"
OLD_SHA = "c348eec265db49286be5441e86fe58845d6ae350"
OLD_DIGESTS = {
    "Kumori-Music-v0.1.8-Windows-x64.exe": "25da421a54f5bfe44ae382e2dea57053f5f59fc5a6a3490cb214b2e92a952c1c",
    "Kumori-Music-v0.1.8-Source.zip": "c3e1fe2af3025381353dab26942b205305f3b181ae94be03e191b01d48679de9",
}


def run(*argv):
    return subprocess.check_output(argv, text=True).strip()


def api(path, method="GET", **fields):
    args = ["gh", "api", "--method", method, f"{REPO_API}/{path}"]
    for key, val in fields.items():
        args.extend(["-f", f"{key}={val}"])
    raw = run(*args)
    return json.loads(raw) if raw else None


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def require(condition, description):
    if not condition:
        raise RuntimeError(description)


def digest(asset):
    return (asset.get("digest") or "").removeprefix("sha256:")


def assets(release_id):
    return api(f"releases/{release_id}/assets?per_page=100")


def by_name(release_id):
    return {a["name"]: a for a in assets(release_id)}


def tag_sha():
    obj = api(f"git/ref/tags/{TAG}")["object"]
    require(obj["type"] == "commit", "Ref must be the existing lightweight release tag")
    return obj["sha"]


def move_tag(expected, destination):
    require(tag_sha() == expected, "Ref changed; not moving it")
    run(
        "git", "-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential",
        "push", "origin", f"--force-with-lease={REF}:{expected}", f"{destination}:{REF}",
    )
    require(tag_sha() == destination, "Tag move did not reach the expected commit")


def remove_asset(asset_id):
    api(f"releases/assets/{asset_id}", method="DELETE")


def rename_asset(asset_id, name):
    out = api(f"releases/assets/{asset_id}", method="PATCH", name=name)
    require(out["id"] == asset_id and out["name"] == name, f"Rename failed: {name}")


def retry(operation):
    for attempt in range(3):
        try:
            return operation()
        except (subprocess.CalledProcessError, RuntimeError):
            if attempt == 2:
                raise
            time.sleep(2**attempt)


def main():
    new_sha = os.environ["GITHUB_SHA"]
    require(os.environ["GITHUB_REPOSITORY"] == REPO, "Not the authorized repository")
    require(os.environ["GITHUB_REF"] == "refs/heads/main", "Requires main")
    require(os.environ["TAG"] == TAG, "Only the requested v0.1.8 may be replaced")
    require(set((os.environ["APP"], os.environ["SRC"])) == set(OLD_DIGESTS), "Asset names changed")
    require(re.fullmatch(r"[0-9a-f]{40}", new_sha) and new_sha != OLD_SHA, "Wrong new SHA")
    require(run("git", "rev-parse", "HEAD") == new_sha, "Checkout SHA mismatch")
    require(api("commits/main")["sha"] == new_sha, "Main advanced; do not publish")
    require(tag_sha() == OLD_SHA, "v0.1.8 is no longer at the expected original tag")

    release = api(f"releases/tags/{TAG}")
    release_id = release["id"]
    require(release["tag_name"] == TAG and not release["draft"] and not release["prerelease"], "Wrong release kind")
    require(not release.get("immutable"), "This release is immutable; left unchanged")
    require(api("releases/latest")["id"] == release_id, "v0.1.8 is no longer latest")
    old_assets = by_name(release_id)
    require(set(old_assets) == set(OLD_DIGESTS), "Unexpected live assets; left unchanged")
    for name, old_hash in OLD_DIGESTS.items():
        require(digest(old_assets[name]) == old_hash, f"Unexpected original digest: {name}")

    notes = Path("notes.md").read_text()
    original_notes = release["body"] or ""
    expected = {name: sha256(name) for name in OLD_DIGESTS}
    require(all(h in notes for h in expected.values()), "Release notes and staged files disagree")
    staged_names = {name: f"stage-{new_sha[:12]}-{name}" for name in OLD_DIGESTS}
    old_names = {name: f"backup-{OLD_SHA[:12]}-{name}" for name in OLD_DIGESTS}

    # Leave both old downloads online while the complete new set is uploaded and checked.
    for canonical, staged in staged_names.items():
        shutil.copyfile(canonical, staged)

    staged_assets = {}
    renamed_or_moved = False
    try:
        run("gh", "release", "upload", TAG, *staged_names.values(), "--repo", REPO)
        found = by_name(release_id)
        require(set(found) == set(OLD_DIGESTS) | set(staged_names.values()), "Unexpected staged asset inventory")
        for name, staged in staged_names.items():
            uploaded = found[staged]
            require(
                uploaded["size"] == Path(name).stat().st_size and digest(uploaded) == expected[name],
                f"New asset did not verify: {name}",
            )
            require(found[name]["id"] == old_assets[name]["id"], "Old asset replaced by another actor")
            staged_assets[name] = uploaded
        require(api("commits/main")["sha"] == new_sha, "Main advanced during staging, no release change")
        require(tag_sha() == OLD_SHA, "Tag moved during staging, no release change")

        # Each rename preserves its asset ID; no deleting working downloads before swap.
        renamed_or_moved = True
        move_tag(OLD_SHA, new_sha)
        for name in OLD_DIGESTS:
            rename_asset(old_assets[name]["id"], old_names[name])
            rename_asset(staged_assets[name]["id"], name)
        api(f"releases/{release_id}", method="PATCH", body=notes)
        verified = by_name(release_id)
        published = api(f"releases/tags/{TAG}")
        for name in expected:
            require(verified[name]["id"] == staged_assets[name]["id"] and digest(verified[name]) == expected[name],
                    f"Final download failed validation: {name}")
        require(tag_sha() == new_sha and published["id"] == release_id
                and published["body"].rstrip("\r\n") == notes.rstrip("\r\n"),
                "Release metadata changed during replacement")
        require(set(verified) == set(OLD_DIGESTS) | set(old_names.values()),
                "Unexpected asset inventory during final verification")
        require(all(verified[old_names[n]]["id"] == old_assets[n]["id"] for n in OLD_DIGESTS),
                "Backup identity unexpectedly changed")
    except BaseException:
        # Restore old download names before removing staging, keeping the old Release usable.
        if renamed_or_moved:
            live = {a["id"]: a for a in assets(release_id)}
            for name, candidate in staged_assets.items():
                if live[candidate["id"]]["name"] == name:
                    retry(lambda n=name, c=candidate: rename_asset(c["id"], staged_names[n]))
            live = {a["id"]: a for a in assets(release_id)}
            for name, original in old_assets.items():
                if live[original["id"]]["name"] != name:
                    retry(lambda n=name, i=original["id"]: rename_asset(i, n))
            if tag_sha() == new_sha:
                retry(lambda: move_tag(new_sha, OLD_SHA))
            if api(f"releases/{release_id}")["body"] != original_notes:
                retry(lambda: api(f"releases/{release_id}", method="PATCH", body=original_notes))
            print("Original v0.1.8 download names and tag restored", file=sys.stderr)
        for a in assets(release_id):
            if a["name"] in staged_names.values():
                retry(lambda i=a["id"]: remove_asset(i))
        raise

    # Public replacement is fully valid before removing redundant backup names.
    # The old release bytes are also preserved outside GitHub.
    for original in old_assets.values():
        retry(lambda i=original["id"]: remove_asset(i))
    require(set(by_name(release_id)) == set(OLD_DIGESTS), "Extra assets remain after cleanup")
    print(release["html_url"], *(f"{name} {expected[name]}" for name in expected), sep="\n")


if __name__ == "__main__":
    def stop(_signum, _frame):
        raise KeyboardInterrupt("Release job interrupted")

    signal.signal(signal.SIGTERM, stop)
    main()
