# Accio PC, compagnon PC

Le logiciel PC de l'appli iPhone Accio PC : il installe, configure et surveille tout ce qu'il faut pour utiliser son PC depuis son iPhone, chez soi et partout.

**En développement : rien d'installable pour l'instant.**

- Windows 11, x64.
- Écrit en Rust ; accès partout par Tailscale intégré (Go).
- Tous droits réservés (`LICENSE`). Le moteur de streaming, programme distinct, est sous GPL-3.0 (`licences/moteur`).

## Compiler

```
cargo build --release
target\release\accio-pc.exe materiel
```
