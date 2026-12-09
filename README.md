# Accio PC, compagnon PC

Le logiciel PC de l'appli iPhone Accio PC : il installe, configure et surveille tout ce qu'il faut pour utiliser son PC depuis son iPhone, chez soi et partout.

**Alpha privée en cours de validation.** Les artefacts de référence sont compilés sur GitHub.

- Windows 11, x64.
- Écrit en Rust ; accès partout par Tailscale intégré (Go).
- Compagnon propriétaire (`LICENSE`). Moteur Punktfunk sous MIT (`moteur-natif/LICENSE-MIT`), pilote AccioVDD et dépendances sous leurs licences respectives.
- Client iOS et iPadOS : [accio-pc-ios](https://github.com/sffinx/accio-pc-ios).

## Compiler

```
cargo build --release
target\release\accio-pc.exe materiel
```

Le moteur épinglé se compile avec `outils/construire-moteur.ps1`. Le paquet natif contient
`punktfunk-host.exe` et `punktfunk-capture-worker.exe`. Les anciens essais de laboratoire
qui attendent un autre exécutable ne valident pas ce paquet.
