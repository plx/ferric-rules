"""The files that run without a container are the ones in the image."""

import hashlib
import json
import sys
import tarfile

# The path of each runtime file in the image, below `usr/`.
PATHS = {
    "clips": "bin/clips",
    "ferric-clips-observer": "local/bin/ferric-clips-observer",
    "libclips.so.6": "lib/libclips.so.6.30",
    "libcrypto.so.3": "lib/libcrypto.so.3",
    "provenance.txt": "local/share/ferric-clips-reference/provenance",
}

# The base image supplies the loader, libc and libm.
COUNT = len(PATHS) + 3


def digest(file) -> str:
    return hashlib.file_digest(file, "sha256").hexdigest()


def image_digests(archive: str) -> dict[str, str]:
    """SHA-256 of every regular file of the image; a later layer replaces an earlier one."""
    digests = {}
    with tarfile.open(archive) as image:
        (manifest,) = json.load(image.extractfile("manifest.json"))
        for layer in manifest["Layers"]:
            with tarfile.open(fileobj=image.extractfile(layer)) as files:
                for entry in files:
                    if entry.isfile():
                        path = entry.name.removeprefix("./").removeprefix("/")
                        digests[path] = digest(files.extractfile(entry))
    return digests


def in_image(name: str, digests: dict[str, str]) -> dict[str, str]:
    """Where the image has the runtime file `name`, and its SHA-256 there."""
    if name in PATHS:
        path = f"usr/{PATHS[name]}"
        return {path: digests[path]} if path in digests else {}
    return {
        path: value
        for path, value in digests.items()
        if path.startswith("usr/lib/") and path.endswith(f"-gnu/{name}")
    }


def main() -> None:
    archive, *files = sys.argv[1:]
    digests = image_digests(archive)
    wrong = []
    for file in files:
        with open(file, "rb") as content:
            expected = digest(content)
        found = in_image(file.rsplit("/", 1)[-1], digests)
        print(f"{file}: {expected} {found}")
        if list(found.values()) != [expected]:
            wrong.append(f"{file}: the image has {found}")
    if wrong or len(files) != COUNT:
        sys.exit("\n".join(wrong) or f"{len(files)} files")


if __name__ == "__main__":
    main()
