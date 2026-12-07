#!/usr/bin/env python3
"""Prépare exactement le moteur épinglé, sur le runner GitHub ou en laboratoire."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys


def git(source, *args):
    return subprocess.check_output(
        ["git", "-C", str(source), *args], text=True, encoding="utf-8"
    ).strip()


def prepare(source):
    recipe = Path(__file__).resolve().parent
    lock = json.loads((recipe / "source.json").read_text(encoding="utf-8"))
    patch = recipe / "accio.patch"
    if hashlib.sha256(patch.read_bytes()).hexdigest() != lock["patch_sha256"]:
        raise ValueError("L’empreinte des adaptations Punktfunk est incorrecte.")
    if not source.exists():
        source.mkdir(parents=True)
        git(source, "init", "--quiet")
        git(source, "-c", "core.autocrlf=false", "fetch", "--depth=1",
            "https://github.com/punktfunk/punktfunk.git", lock["upstream"])
        git(source, "-c", "core.autocrlf=false", "checkout", "--detach", "FETCH_HEAD")
    if git(source, "rev-parse", "HEAD") != lock["upstream"]:
        raise ValueError("La révision source du moteur est inattendue.")
    git(source, "diff", "--exit-code")
    tree = git(source, "write-tree")
    if tree != lock["tree"]:
        git(source, "diff", "--cached", "--exit-code")
        git(source, "apply", "--check", "--index", str(patch))
        git(source, "apply", "--index", str(patch))
    if git(source, "write-tree") != lock["tree"]:
        raise ValueError("Le source adapté diffère de la version validée.")
    # Un fichier ignoré ou non suivi pourrait modifier le comportement de Cargo.
    if git(source, "ls-files", "--others"):
        raise ValueError("Le dossier du moteur contient des fichiers supplémentaires.")
    print(f"Moteur vérifié : {lock['tree']}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage : prepare.py <dossier du moteur>")
    prepare(Path(sys.argv[1]).resolve())
