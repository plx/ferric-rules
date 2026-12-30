"""Write the FERRIC-CLIPS-PROVENANCE record from the files that go in the image."""

import argparse
import hashlib
from pathlib import Path


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package-version", required=True)
    parser.add_argument("--platform", required=True)
    parser.add_argument("--clips", type=Path, required=True)
    parser.add_argument("--library", type=Path, required=True)
    parser.add_argument("--base-name", required=True)
    parser.add_argument("--base-index", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    engine_version, _, _ = args.package_version.partition("-")
    fields = (
        "FERRIC-CLIPS-PROVENANCE",
        "1",
        engine_version,
        args.package_version,
        args.platform,
        sha256(args.clips),
        sha256(args.library),
        # The digest of an image is that of its index.
        f"{args.base_name}@sha256:{sha256(args.base_index)}",
    )
    args.output.write_text("|".join(fields) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
