# Accio PC, compagnon Windows

Dépôt public : aucun secret, identifiant, adresse de machine ou diagnostic personnel dans les fichiers, commits et journaux CI.

## Architecture actuelle

- Compagnon Rust propriétaire `accio-pc.exe` : installateur, interface, service, mode autonome et désinstallation.
- Client iOS et iPadOS : `sffinx/accio-pc-ios`. Interfaces et comportements personnalisés à préserver.
- Moteur Punktfunk épinglé : `moteur-natif/source.json`, correctif `accio.patch`, exécutables `punktfunk-host.exe` et `punktfunk-capture-worker.exe`. Préparation par `prepare.py`, compilation GitHub de référence ; `outils/construire-moteur.ps1` sert aux essais locaux.
- Contrôle du moteur par HTTPS local épinglé et jeton protégé ; média natif chiffré. Aucun repli automatique sur un ancien transport.
- `src/collage.rs`, `src/presse_papiers.rs`, protocole ACCIO1, association par QR/code manuel, diagnostics, choix d’écran et restauration sont des fonctions du compagnon à conserver.
- AccioVDD reste notre pilote d’écran. Le mode autonome reste sans élévation, sous le compte connecté ; le service est prioritaire.
- Tailscale intégré : pont Go, routes du compagnon et des médias natives ; aucune ouverture de port sur la box.
- `docs/installation.md`, `docs/canal.md`, `docs/collage.md`, `docs/compatibilite.md` décrivent les contrats. `docs/post-quantique.md` décrit la protection post-quantique, ses limites externes et l'association v3. Le journal de mission et la conception sont dans le dossier de gestion Accio PC, hors de ce dépôt public.

## Validations et protection du PC

- Branche de nettoyage : `codex/accio-native-only`. Ne pas confondre compilation réussie et parité physique sur iPhone.
- Retrait complet des anciens adaptateurs encore à terminer : leur présence dans `config_moteur` ou les anciens essais ne signifie pas qu’ils sont utilisés par une session native.
- Les anciens essais qui exigent `accio-pc-moteur.exe` ne sont pas compatibles avec les paquets natifs. Ne pas reconstruire ni installer cet ancien moteur pour les faire réussir.
- Les essais de pilotes, certificats, politique de sécurité et installation se font en VM avec inventaire et restauration. Une autorisation explicite peut permettre un essai ciblé sur l’hôte ; elle ne permet pas de modifier ses protections ni ses autres installations.
- Actions élevées regroupées, fenêtre cachée, résultats dans un fichier. Ne jamais fermer ni réinstaller un autre profil de connexion pour tester Accio PC.
- Conserver les identités protégées DPAPI ; vérifier leur relecture avant de retirer une ancienne copie en clair. Ne jamais réimporter une identité révoquée.
- Bibliothèque `src/lib.rs` : installation avec reçus et rollback, manifeste à signature hybride Ed25519 + ML-DSA-87 (crate `securite/`), chemins/tailles/SHA-256 contrôlés. Les nouveaux paquets exigent le moteur natif. Lire les reçus historiques reste nécessaire à la désinstallation et à la restauration.
- MSBuild Visual Studio 2022 pour le WDK, pas une version choisie arbitrairement par `vswhere -latest`.

## Règles

- Contrats du tube et d'ACCIO1 : crate `protocole/`, indépendante de Windows et du compagnon.
  Conserver v1 sans négociation explicite pour les anciens clients ; nouveau bonjour avant toute
  commande, intersection des versions et capacités, refus avant mutation si une capacité manque.
  Ne pas confondre capacité implémentée, disponibilité matérielle et autorisation. Contrat et
  exemples complets : `docs/canal.md`. Essais : `essai-canal versions` et `essai-collage … versions`.
  `cargo test` et Clippy à la racine incluent la crate. Pas de dépendance externe ajoutée pour elle.


- Banc historique du collage par le service, à adapter et revalider avec le profil natif : `outils/essai-collage-service.ps1`, élevé et caché.
  Aucun pilote installé et aucun compte requis. Certificat client synthétique dans le seul
  moteur d'essai ; arrêt si un service d'essai, son dossier ou un pilote d'essai existe déjà.
  Le 3 décembre 2026 : migration DPAPI, collage et copie entre sessions, ACCIO1, règle du
  pare-feu créée puis retirée et nettoyage vérifiés. Rapports dans le dossier local des essais.
  Migration des clés : relire et déchiffrer `cle.dpapi`, puis comparer à `cle.pem` avant de
  retirer celle-ci. Une copie corrompue ou différente conserve l'ancienne clé et arrête la migration.

- **Compiler et tester sur le PC de développement d'abord**, pas en poussant pour voir. GitHub Actions reste la compilation de référence : les versions publiées en sortent.
- **Rust 1.91.1**, fixé par `rust-toolchain.toml` (ici comme sur GitHub). Avant chaque commit : `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Aucun avertissement accepté.
- **Go 1.27.4** sur le PC de développement : installé pour l'utilisateur (`%LOCALAPPDATA%\Programs\Go`, archive officielle, SHA-256 vérifié), sans droits d'administrateur. Avant chaque commit dans `reseau/` : `gofmt -l .`, `go mod tidy -diff`, `go vet ./...` (dans `reseau/pont`, toujours avec `-tags ts_omit_logtail`), et les essais du module.
- **Go** : mêmes versions que le pont de l'appli iPhone (Go 1.27.4, `tailscale.com` v1.106.4, poignée de main WireGuard hybride ML-KEM-768 dès 1.106.3). Changer les deux ensemble.
- `unsafe` seulement pour les appels au système, chacun avec un commentaire `SAFETY:`. Le code propre à Windows reste dans des modules `#[cfg(windows)]` : pas de couche d'abstraction tant qu'aucun portage n'est engagé.
- Pas de `unwrap()` ni de `expect()` hors des tests : les erreurs remontent avec leur cause.
- Textes visibles, journaux et messages d'erreur en français, avec les accents. Pas de nom de technologie interne dans l’interface.
- **Aucun nom des anciens moteurs dans ce qui est livré, même caché** (décision du 2026-12-03) : exécutables, pilote, fichiers, journaux, fenêtres, profils, certificats. Seulement dans `licences/` et « À propos ». La compilation GitHub le vérifie (`outils/verifier-noms.ps1`) ; tout nouveau fichier livré doit y passer.
- Actions GitHub épinglées par empreinte de commit, droits minimaux (`contents: read`).
- Commits en français, qui disent quoi et pourquoi, **sans ligne `Co-Authored-By` ni signature d'agent**.
- Ne jamais prétendre avoir testé ce qui ne l'a pas été. Ce qui ne peut pas être testé ici (GPU AMD et Intel, autres réseaux) est signalé à chaque version.

- Temps de connexion côté PC : `outils/mesurer-connexion.ps1 -Journal <service.log>`. Comparer dans les mêmes conditions dix lancements avant et après. Le premier paquet vidéo doit également être confirmé par le client de test. L’identifiant du journal est propre à chaque démarrage du moteur.

- Résistance du service : les délais de récupération SCM, le plafond de relances du moteur et la rotation sont décrits dans `docs/installation.md`. Tester un crash uniquement sur un service de laboratoire dont le nom et le chemin ont été vérifiés.

## Licence

**Logiciel propriétaire, tous droits réservés** (`LICENSE`, décision du 2026-12-03). Ne jamais présenter le projet comme libre ou open source.

- **Bibliothèques** : licences permissives seulement (MIT, Apache-2.0, ISC, BSD, Zlib, Unicode, Unlicense, CC0, BSL-1.0) ; MPL-2.0 admise sans modification ; Slint Individual pour le projet personnel du titulaire, sous réserve de ses droits effectifs. Aucun logo ni crédit visuel, uniquement les fichiers légaux obligatoires. La compatibilité des dépendances ne prouve pas l’activation du contrat. Aucune GPL, LGPL ni AGPL. Vérifié à chaque compilation GitHub (`outils/verifier-licences.ps1`, Rust et pont Go) ; le lancer avant d'ajouter une dépendance.
- **Moteur** : Punktfunk épinglé, programme distinct. Recette et correctif dans `moteur-natif/`, licence MIT et attributions conservées. Les sources et recettes du précédent moteur ont été retirées ; leur historique Git conserve leur provenance.
- **Pilote d'écran** : dérivé de code sous MIT (Virtual Display Driver), mentions gardées (`pilote/ecran-virtuel/LICENSE-amont`).
- Tailscale (BSD-3-Clause) et les autres licences tierces seront livrées avec l'installateur.
