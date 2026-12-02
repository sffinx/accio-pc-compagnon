# Accio PC, compagnon PC

Codex = tout agent IA. Ce dépôt est **public** : aucune donnée personnelle (nom, adresse, compte, IP, chemin d'une machine), aucun secret, aucune clé privée, ni dans le code, ni dans les commits, ni dans les journaux de compilation.

## Ce que c'est

Le côté PC de l'appli iPhone Accio PC (dépôt `sffinx/moonlight-ios-bureau`). Un seul exécutable Rust, `accio-pc.exe`. Selon la façon dont il est lancé : installateur, interface (fenêtre et zone de notification), service Windows, désinstallation. Il embarque et pilote le moteur de streaming (Sunshine) et l'accès partout (Tailscale intégré, tsnet).

La conception complète (architecture, association par QR code, synchronisation, signature, tests, décisions) est dans le document « Compagnon PC - conception.md » du dossier de gestion du PC, hors de ce dépôt. Le lire avant une décision d'architecture.

## État

- `accio-pc materiel [--json]` : cartes graphiques et encodeur attendu, écrans (définition, fréquence, échelle), version de Windows.
  - Les adaptateurs DXGI en double (même modèle PCI, autre LUID, sans écran) sont regroupés : les pilotes d'écran virtuel (IddCx) en créent un par écran virtuel installé.
- `reseau/` (Go) : mesure du coût CPU du relais UDP par Tailscale intégré (`go test -run TestCoutRelaisUDP -v`), lancée par la compilation GitHub. Résultat dans l'artefact `mesure-reseau`.
  - Mesures du 2026-12-01, liaison directe, aucune perte de 15 à 100 Mb/s. Coût du relais, les deux bouts comptés, en part d'un cœur :
    - Intel Core i5-12400F (12 cœurs logiques) : 13 % à 15 Mb/s, 14 % à 30, 30 % à 60, 44 % à 100. Soit 1,9 % du processeur à 30 Mb/s ;
    - machine GitHub à 4 cœurs : 25 %, 42 %, 60 %, 92 %.

    Côté PC seul, environ la moitié. Mémoire Go des deux nœuds : environ 30 Mo.
  - `go.mod` contient les modules de test de Tailscale (serveur de coordination local) : ils ne vont pas dans l'exécutable.
- `reseau/pont/` (Go) : **le pont réseau**, `accio-pc-reseau.exe`. Nœud Tailscale intégré (tsnet) qui relaie vers le moteur, par la boucle locale, les seuls ports de l'appli iPhone : TCP base − 5, − 3 (collage), base, + 21 ; UDP + 9, + 10, + 11, + 13. L'administration du moteur (base + 1) n'est jamais relayée.
  - Processus à part, lancé par le service (pur Go, sans cgo) : une panne du réseau ne fait pas tomber le service, qui le relance ; pas de chaîne de compilation C en plus. Protocole : une commande par ligne en entrée (`connexion`, `prolonger`, `pause`, `reprise`, `deconnexion`, `arret` ; fin de l'entrée = arrêt), l'état en JSON en sortie à chaque changement, journal français sur la sortie d'erreur. Détail en tête de `main.go`.
  - Aucune interrogation périodique : l'état suit les événements du nœud (`WatchIPNBus`).
  - Seuls les appareils **du même compte** que le PC passent (`WhoIs` à chaque connexion TCP et à chaque nouvelle session UDP ; nœuds étiquetés et partagés refusés). `-autres-comptes` lève cette limite.
  - **`-tags ts_omit_logtail` obligatoire** : dans tailscale.com v1.106.1, tsnet envoie ses journaux à Tailscale, lien de connexion compris, sans regarder `TS_NO_LOGS_NO_SUPPORT`. L'étiquette coupe cet envoi et celui des statistiques de sockets ; `sans_envoi_journaux.go` empêche toute compilation sans elle.
  - Le lien de connexion ne sort que dans l'état publié (pour l'interface), jamais dans le journal : vérifié par les essais.
  - Une connexion relance le nœud avec ses réglages complets (`Start`, comme `tailscale up`) : après une déconnexion, Tailscale repart de réglages neufs, et le nœud perdait son nom et rejoignait le serveur de coordination par défaut (constaté dans les essais, corrigé).
  - Le moteur voit chaque appareil comme venant de ce PC (127.0.0.1) : sa config doit **exiger le chiffrement du flux sur le réseau local** (`lan_encryption_mode = 2`), pas seulement à distance.
  - **Essais du 2026-12-02** (`go test -tags ts_omit_logtail`, coordination et relais DERP locaux, faux moteur en écho, sans compte ni Internet), 9 sur 9, trois passes : relais TCP et UDP de bout en bout, source vue par le moteur en boucle locale ; administration injoignable ; appareil d'un autre compte refusé en TCP et en UDP ; pause gardée puis reprise ; connexion par lien, déconnexion, reconnexion au même serveur avec le même nom ; exécutable piloté par son entrée et arrêté par la fin de celle-ci. Non fait : détecteur de concurrence (`-race`, il demande cgo), essai avec un vrai compte et l'appli iPhone.
  - Exécutable : 22,7 Mo (`-trimpath -ldflags="-s -w"`).
- `src/reseau.rs` : côté Rust du pont. Lance `accio-pc-reseau.exe` (à côté de `accio-pc.exe`, sans fenêtre), lit son état, lui passe les commandes, l'arrête par la fin de son entrée (de force après un délai). `EtatReseau` n'a pas `Debug` et une ligne d'état illisible n'est jamais recopiée : le lien ne peut pas fuir dans un journal. Essayé contre un faux pont (même protocole, PowerShell 7) ; le vrai pont est essayé de son côté (`TestProcessus`).
  - `accio-pc essai-reseau [--base 51989]` : le pont vers le moteur d'essai, état affiché, commandes au clavier, sans droits d'administrateur. Compiler d'abord le pont à côté : dans `reseau/pont`, `go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe`. **Pas encore lancé** : il se connecte au vrai service de Tailscale et demande la connexion au compte de l'utilisateur.
  - Reste pour le service : lancer le pont avec le moteur, dossier d'état réservé au système (`ProgramData\Accio PC\Reseau`, mêmes droits que les réglages de l'écran), relance s'il s'arrête, état transmis à l'interface.
- `src/moteur.rs` : interface d'administration du moteur (HTTPS sur ce PC, port de base + 1), certificat du moteur **épinglé** (vérificateur rustls qui compare le certificat octet pour octet ; les signatures TLS restent vérifiées). Une connexion par requête, HTTP/1.1 minimal.
  - Routes utilisées, vérifiées dans le code de Sunshine v2026.914.233613 : `GET /api/pin` (demandes en attente : `id`, `name`, `address`), `POST /api/pin` (`pairing_id`, `pin` de **4 chiffres exactement**, `name`), `GET /api/clients/list`, `POST /api/clients/unpair` (`uuid`). La documentation de Sunshine écrit `/api/unpair` : c'est faux, la route est `/api/clients/unpair`.
  - Pas de jeton anti-falsification : le moteur l'exige seulement des requêtes portant `Origin` ou `Referer` (navigateurs). Une demande d'appairage expire au bout de 5 minutes dans le moteur.
- `src/association.rs` : association par QR code. Contenu `ACCIO:1:<jeton>:<empreinte>:<code>:<adresse>[:<port>]` (détail en tête du fichier), QR code version 6 au niveau H, pointillé, repères carrés, flamme au centre.
  - L'iPhone devra envoyer le jeton comme nom d'appareil (`devicename`) : le compagnon n'accepte que la demande qui le porte. Moonlight envoie « roth » : seul l'essai (`essai_local`) accepte une demande venue de ce PC.
  - **Essai de bout en bout réussi le 2026-12-01** : `accio-pc essai-association --retirer-ensuite` avec le moteur d'essai, et Moonlight 6.2.0 en client (`Moonlight.exe pair 127.0.0.1:51989 --pin <code>`). Demande reçue, code donné par le compagnon, appareil appairé puis retiré en 1,8 s. Le QR code produit est lu par OpenCV et ZXing à 320 et 192 px avec flou, par ZXing à 128 px.
- `src/service.rs` : service Windows qui garde le moteur en marche dans la session ouverte, sur le modèle de `tools/sunshinesvc.cpp` de Sunshine. Le moteur tourne sous le compte système, dans un objet tâche « tuer à la fermeture ». Il est relancé 3 s après un arrêt, et arrêté proprement par Ctrl+C (processus d'aide `arreter-moteur`), de force après 20 s.
  - **Essai du 2026-12-01** (`essai-service installer|retirer`, droits d'administrateur) : moteur lancé sous « AUTORITE NT\Système » dans la session 1, interface en écoute ; relancé 3,5 s après un arrêt brutal ; service et moteur disparus au retrait.
  - Arrêt propre d'un moteur complètement démarré, **vérifié** le 2026-12-01 : « Interrupt handler called », désenregistrement mDNS, arrêt en 46 ms, sans arrêt forcé.
- `pilote/ecran-virtuel/` : notre pilote d'écran virtuel, dérivé de Virtual Display Driver (MIT). Tube réservé au système et aux administrateurs, fermé au réseau, défauts de lecture des commandes corrigés, identifiants propres à Accio PC. Détail et compilation dans son `LISEZMOI.md`.
  - Compile sans avertissement ici (sans Spectre, pour vérifier les modifications), et dans GitHub Actions avec Spectre (tâche `pilote`, `windows-2022`).
  - `src/ecran_virtuel.rs` l'installe (SetupAPI), écrit ses réglages, l'active ou le désactive, impose le mode et le retire avec son paquet. `essai-ecran installer|afficher|masquer|lister|retirer`.
  - Le pilote affiche **toujours au moins un écran** (son code remplace 0 par 1). Hors session, le périphérique est donc désactivé (`CM_Disable_DevNode`) ; afficher = réglages, activation, puis mode imposé (`ChangeDisplaySettingsExW`), car Windows garde sinon la définition retenue pour cet écran (constaté : 1920 × 1080 gardé, seule la fréquence prise).
  - Le mode s'impose depuis la session ouverte (le moteur lancera ces commandes comme ses commandes de préparation), pas depuis le service en session 0.
  - L'écran est reconnu par l'identifiant matériel que Windows donne à son adaptateur (`Root\AccioVDD`), indépendant de la langue.
  - **Essai du 2026-12-01** (compilé avec Spectre, signé avec un certificat de développement d'un jour, puis retiré) : installation, périphérique « Accio PC - écran virtuel » en état OK. Un programme sans droits d'administrateur est **refusé** par le tube (« Access denied »). Retrait : périphérique, paquet, dossier et certificat partis ; la clé parente vide restait, c'est corrigé (`nettoyer`).
  - **Essai n° 3 du 2026-12-01** : pilote installé et laissé désactivé (aucun écran en plus) ; écran affiché (`\\.\DISPLAY133`), mode 2796 × 1290 à 120 Hz accepté par Windows ; masqué ; retrait par le compagnon seul sans aucun reste (périphérique, paquet, clé `HKLM\SOFTWARE\Accio PC`, dossier `ProgramData\Accio PC`, certificat).
    - L'écran a disparu 2 s après l'affichage : une session du profil téléphone tournait avec `vdisplay --exclusive`, qui éteint tout autre écran. Conflit propre à ce PC de développement (le compagnon remplacera vdisplay). Depuis, `afficher` relit le mode appliqué (`EnumDisplaySettingsW`) juste après l'avoir imposé, et échoue s'il diffère.
    - Même conflit le 2026-12-02 (essai de 11:08) : le gardien d'écran du profil téléphone éteignait l'écran d'essai une seconde après chaque affichage, et le 2e affichage échouait. Depuis, ce gardien (scripts privés du PC) laisse allumés les écrans `Root\AccioVDD`, et l'essai élevé note si l'écran est encore branché avant chaque masquage. Le gardien corrigé n'a pas encore servi avec un écran d'essai : la session téléphone s'est terminée avant l'affichage de l'essai suivant.
  - **Installer le pilote redémarrait les autres écrans virtuels du PC** (constaté le 2026-12-02, `C:\Windows\INF\setupapi.dev.log`). La DLL était copiée dans `drivers\UMDF` (« Existing files modified ») ; Windows redémarrait alors tous les périphériques d'affichage du même service `WUDFRd` : ici Parsec, MuMuPlayer et SudoVDA. SudoVDA, ouvert par un logiciel, refusait (« Query-removal vetoed ») : d'où le redémarrage demandé à chaque installation. L'installation de SudoVDA fait la même chose (même journal) ; le modèle IddCx de Microsoft copie aussi dans `drivers\UMDF`.
    - Corrigé le 2026-12-02 : DLL lancée depuis le magasin de pilotes (`DIRID 13`), INF limité à Windows 11. **Vérifié** (essai de 11:29) : aucun autre périphérique redémarré, aucun fichier hors du magasin, plus de redémarrage demandé, installation en 1,3 s au lieu de 6,9 s, paquet retiré du magasin au retrait. InfVerif `/w` et `/k` passent.
    - Avertissement restant dans `setupapi.dev.log` : « Using WDF schema version 2.23 when section requires version 2.25 ». Le même apparaît pour SudoVDA (UMDF 2.25 lui aussi) ; aucun effet constaté.
  - **EDID repris du projet d'origine** : fabricant `MTT` (attribué à Moore Threads dans le registre des identifiants PNP), produit `0x1337`. Windows range les réglages d'un écran (définition, échelle, position) sous cet identifiant : ils auraient été partagés avec un Virtual Display Driver installé sur le même PC.
    - Corrigé le 2026-12-02 : `ACX0001` (`ACX` libre dans `pnp.ids` de hwdata ce jour-là, pas enregistré pour Accio PC), dans l'EDID intégré et dans `modifyEdid`. **Vérifié** : Windows voit l'écran comme `DISPLAY\ACX0001`.
  - **Arrêt du périphérique** (vérifié le 2026-12-01 à 13:27) : le tube restreint empêchait l'hôte du pilote (LocalService) de s'y connecter pour réveiller son fil ; chaque arrêt attendait 60 s. Corrigé par `CancelSynchronousIo` : installation puis désactivation en 7 s au lieu de 68 s, retrait d'un périphérique déjà désactivé instantané.
  - **Désactiver le périphérique quand l'écran est affiché prenait 61 s** (essai n° 4 du 2026-12-01). Le journal du pilote allait jusqu'à « Driver Unloaded » dans la même seconde, puis Windows notait l'hôte du pilote bloqué et tué (événements 10111 et 10120 de DriverFrameworks-UserMode).
    - Cause : le cache statique des périphériques Direct3D du pilote n'était libéré qu'à la destruction des variables statiques de la DLL, sous le verrou du chargeur de Windows : interblocage.
    - Correction du 2026-12-02 : cache vidé par `EvtDriverUnload`, avant la libération de la DLL. Compilée sans avertissement.
    - **Vérifiée le 2026-12-02 à 11:17** (`outils/essai-ecran-admin.ps1`, 2796 × 1290 à 120 Hz, deux cycles) : écran affiché en 2,0 puis 0,5 s, encore branché avant chaque masquage, masqué en 0,3 puis 0,2 s ; un périphérique Direct3D libéré à chaque déchargement ; aucun événement 10110, 10111 ni 10120 ; retrait sans reste. Essai de 11:08 : masquage en 0,3 s aussi, mais l'écran avait été éteint avant (voir le conflit plus haut).
    - Refait à 11:29 avec les deux corrections plus haut : affichage en 0,8 puis 0,6 s, masquage en 0,2 s les deux fois, aucun événement, retrait sans reste.
  - Journal détaillé du pilote : `afficher … --journal` (`<logging>` et `<debuglogging>` dans `vdd_settings.xml`), fichiers dans `<VDDPATH>\Logs`. Diagnostic seulement, il grossit vite.
  - `outils/essai-ecran-admin.ps1` : essai complet élevé (signature d'un jour, installation, cycles afficher / masquer chronométrés, événements de Windows, retrait sans reste), rapport dans `%LOCALAPPDATA%\AccioPC-dev\essais`. Compiler avant, sans droits d'administrateur.
  - Scripts élevés de développement : attendre le seul processus (`WaitForExit`), pas `Start-Process -Wait`, qui attend aussi les processus d'aide de la compilation C++ restés ouverts ; MSBuild avec `/nodeReuse:false`.
  - MSBuild de Visual Studio 2022 (chemin du `LISEZMOI.md`), pas le plus récent trouvé par `vswhere -latest` : le WDK ne s'intègre qu'à Visual Studio 2022, et avec les Build Tools 18 l'édition des liens échoue (`WdfFunctions`, `IddFunctions` introuvables).
- `outils/moteur-essai.ps1` : moteur d'essai pour le développement. C'est une copie de Sunshine dans `%LOCALAPPDATA%\AccioPC-dev\moteur`, port 51989, identifiants aléatoires, sans droits d'administrateur. `-Arreter`, `-Supprimer`.
  - Il s'annonce sur le réseau local (mDNS) : un iPhone voisin peut le voir. L'arrêter après chaque essai.
  - Premier lancement : le pare-feu de Windows pose une question, « Annuler » suffit (essais en boucle locale).
  - Client d'essai : une copie de Moonlight portable sans identité dans `%LOCALAPPDATA%\AccioPC-dev\moonlight`. Lancer `Moonlight.exe` depuis son dossier (sinon il crée une autre identité) ; en mode `pair`, sa fenêtre reste ouverte, la fermer à la fin.

## Règles

- **Compiler et tester sur le PC de développement d'abord**, pas en poussant pour voir. GitHub Actions reste la compilation de référence : SignPath ne signe que ce qui en sort, donc les versions publiées viennent de là.
- **Rust 1.91.1**, fixé par `rust-toolchain.toml` (ici comme sur GitHub). Avant chaque commit : `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Aucun avertissement accepté.
- **Go 1.27.4** sur le PC de développement : installé pour l'utilisateur (`%LOCALAPPDATA%\Programs\Go`, archive officielle, SHA-256 vérifié), sans droits d'administrateur. Avant chaque commit dans `reseau/` : `gofmt -l .`, `go mod tidy -diff`, `go vet ./...` (dans `reseau/pont`, toujours avec `-tags ts_omit_logtail`), et les essais du module.
- **Go** : mêmes versions que le pont de l'appli iPhone (Go 1.27.4, `tailscale.com` v1.106.1). Changer les deux ensemble.
- `unsafe` seulement pour les appels au système, chacun avec un commentaire `SAFETY:`. Le code propre à Windows reste dans des modules `#[cfg(windows)]` : pas de couche d'abstraction tant qu'aucun portage n'est engagé.
- Pas de `unwrap()` ni de `expect()` hors des tests : les erreurs remontent avec leur cause.
- Textes visibles, journaux et messages d'erreur en français, avec les accents. Pas de nom de technologie (Sunshine, Tailscale) dans l'interface.
- Actions GitHub épinglées par empreinte de commit, droits minimaux (`contents: read`).
- Commits en français, qui disent quoi et pourquoi, **sans ligne `Co-Authored-By` ni signature d'agent**.
- Ne jamais prétendre avoir testé ce qui ne l'a pas été. Ce qui ne peut pas être testé ici (GPU AMD et Intel, autres réseaux) est signalé à chaque version.

## Licence

GPL-3.0 (`LICENSE`). Composants tiers : Sunshine (GPL-3.0), Tailscale (BSD-3-Clause), Virtual Display Driver (MIT). Leurs licences et mentions seront livrées avec l'installateur.
