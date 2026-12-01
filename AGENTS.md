# Accio PC, compagnon PC

Codex = tout agent IA. Ce dépôt est **public** : aucune donnée personnelle (nom, adresse, compte, IP, chemin d'une machine), aucun secret, aucune clé privée, ni dans le code, ni dans les commits, ni dans les journaux de compilation.

## Ce que c'est

Le côté PC de l'appli iPhone Accio PC (dépôt `sffinx/moonlight-ios-bureau`). Un seul exécutable Rust, `accio-pc.exe`. Selon la façon dont il est lancé : installateur, interface (fenêtre et zone de notification), service Windows, désinstallation. Il embarque et pilote le moteur de streaming (Sunshine) et l'accès partout (Tailscale intégré, tsnet).

La conception complète (architecture, association par QR code, synchronisation, signature, tests, décisions) est dans le document « Compagnon PC - conception.md » du dossier de gestion du PC, hors de ce dépôt. Le lire avant une décision d'architecture.

## État

- `accio-pc materiel [--json]` : cartes graphiques et encodeur attendu, écrans (définition, fréquence, échelle), version de Windows.
  - Les adaptateurs DXGI en double (même modèle PCI, autre LUID, sans écran) sont regroupés : les pilotes d'écran virtuel (IddCx) en créent un par écran virtuel installé.
- `reseau/` (Go) : mesure du coût CPU du relais UDP par Tailscale intégré (`go test -run TestCoutRelaisUDP -v`), lancée par la compilation GitHub. Résultat dans l'artefact `mesure-reseau`.
  - Première mesure (2026-12-01, machine GitHub à 4 cœurs, liaison directe) : aucune perte à 15, 30, 60 et 100 Mb/s. Coût du relais, les deux bouts comptés : 25 % d'un cœur à 15 Mb/s, 42 % à 30, 60 % à 60, 92 % à 100. Côté PC seul, environ la moitié. Mémoire Go des deux nœuds : 27 Mo.
  - `go.mod` contient les modules de test de Tailscale (serveur de coordination local) : ils ne vont pas dans l'exécutable. Quand le pont réel sera écrit, garder la mesure dans ce module ou la séparer si la liste gêne l'audit.

## Règles

- **Rust 1.91.1**, fixé par `rust-toolchain.toml` (ici comme sur GitHub). Avant chaque commit : `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Aucun avertissement accepté.
- **Go** : mêmes versions que le pont de l'appli iPhone (Go 1.27.4, `tailscale.com` v1.106.1). Changer les deux ensemble.
- `unsafe` seulement pour les appels au système, chacun avec un commentaire `SAFETY:`. Le code propre à Windows reste dans des modules `#[cfg(windows)]` : pas de couche d'abstraction tant qu'aucun portage n'est engagé.
- Pas de `unwrap()` ni de `expect()` hors des tests : les erreurs remontent avec leur cause.
- Textes visibles, journaux et messages d'erreur en français, avec les accents. Pas de nom de technologie (Sunshine, Tailscale) dans l'interface.
- Actions GitHub épinglées par empreinte de commit, droits minimaux (`contents: read`).
- Commits en français, qui disent quoi et pourquoi, **sans ligne `Co-Authored-By` ni signature d'agent**.
- Ne jamais prétendre avoir testé ce qui ne l'a pas été. Ce qui ne peut pas être testé ici (GPU AMD et Intel, autres réseaux) est signalé à chaque version.

## Licence

GPL-3.0 (`LICENSE`). Composants tiers : Sunshine (GPL-3.0), Tailscale (BSD-3-Clause), Virtual Display Driver (MIT). Leurs licences et mentions seront livrées avec l'installateur.
