# Moteur de streaming

`accio-pc-moteur.exe` : le moteur qui capture l'écran, encode et envoie le flux à l'appli iPhone. C'est Sunshine v2026.914.233613 (GPL-3.0), la version que l'appli iPhone connaît, compilé par nos soins avec un seul changement de fond : **aucun nom « Sunshine » ni « Moonlight » n'apparaît nulle part** dans ce qui est livré. Ni à l'écran, ni dans un fichier, une fenêtre cachée, le pilote NVIDIA, le certificat ou le journal. Seuls les textes de licence (`licences/moteur`) et « À propos » nomment le projet d'origine, comme la GPL l'exige.

## Pourquoi le compiler

Le binaire officiel, même renommé et avec ses ressources réécrites, gardait (constaté le 2026-12-03) :

- un profil du pilote NVIDIA « SunshineStream » pour « sunshine.exe », visible dans le panneau NVIDIA ;
- une fenêtre cachée « Sunshine Session Monitor Window » ;
- 282 « Sunshine » et 5 « Moonlight » dans le code : messages du journal, et donc du rapport de diagnostic ;
- un certificat « Sunshine Gamestream Host » ;
- les variables `SUNSHINE_CLIENT_*` données aux commandes de session ;
- le nom de secours « Sunshine » sur le réseau.

Aucun réglage ne les enlève. Décision du 2026-12-03 : compiler le moteur nous-mêmes.

## Ce qui change par rapport au source d'origine

1. **Noms** (`renommer-source.ps1`, mécanique, dans `src\`) : identifiants C++ (gardés dans l'exécutable pour les exceptions et les fonctions), chaînes (messages, fenêtre, profil NVIDIA, certificat, variables d'environnement `ACCIO_CLIENT_*`, états `ACCIO_SERVER_FREE` / `_BUSY`). Les commentaires et les macros données par CMake ne changent pas : ils n'entrent pas dans l'exécutable.
   - L'appli iPhone ne lit que la fin de l'état du serveur (`_SERVER_BUSY`) : le protocole reste compatible.
   - Le profil du pilote NVIDIA s'appelle « Accio PC » et vise `accio-pc-moteur.exe` seulement.
2. **Construction et ressources** (`correctifs/01-construction-et-ressources.patch`) :
   - exécutable `accio-pc-moteur.exe` ;
   - ressources de version « Accio PC - diffusion » ;
   - ni interface web (jamais ouverte ; plus de Node.js à la compilation), ni outils annexes ;
   - nom du moteur donné au code : « Accio PC ».
3. **Test des encodeurs gardé** (`correctifs/02-cache-encodeurs.patch`) : Sunshine refaisait ce test (environ 3 s) à chaque session, car l'écran virtuel change la liste des écrans. Il n'est refait que si les cartes graphiques elles-mêmes changent (identifiant, pilote, mémoire). Correctif écrit pour le profil téléphone du PC de développement, essayé sur 12 vraies connexions le 2026-12-02.
4. **Profil NVIDIA** (`correctifs/03-retrait-profil-nvidia.patch` à `06-recu-profil-nvidia.patch`). La commande `--query-nvprefs-profile` lit le profil Accio PC sans lancer la diffusion. Elle renvoie 10 pour un profil absent et 11 pour un profil présent. Le moteur transforme le fichier de suivi en reçu après création et enregistrement du profil. L'installateur conserve le profil préexistant et utilise `--remove-nvprefs-profile` pour celui dont la création est confirmée.
5. **Clé privée chiffrée** (`correctifs/04-cle-dpapi.patch`) : si le fichier de la clé (`pkey`) se termine par `.dpapi`, le moteur la crée chiffrée par DPAPI avec la clé de la machine (`CryptProtectData`, `CRYPTPROTECT_LOCAL_MACHINE`, entropie « Accio PC - cle du moteur ») et la déchiffre en mémoire pour ses serveurs HTTPS (`http::read_pkey`, constructeur de Simple-Web-Server qui prend la clé en mémoire). Elle n'est jamais écrite en clair. Le compagnon la lit de même pour le canal à double certificat, qui présente le même certificat (`src/identite.rs`), et chiffre au démarrage la clé en clair d'une installation plus ancienne (`config_moteur::preparer`). Essayé le 2026-12-03 : clé créée chiffrée, appairage en HTTPS, canal (`outils/essai-collage.ps1`).
6. **Compilation** (`outils/construire-moteur.ps1`) :
   - pas d'icône de notification (`SUNSHINE_ENABLE_TRAY=OFF`), icône `ressources/accio-pc.ico` ;
   - chemins de compilation retirés de l'exécutable (`-ffile-prefix-map`), horodatage PE à zéro, symboles retirés.

## Horodatage des connexions

Le service transmet le chemin de son journal au moteur dans la variable d’environnement privée `ACCIO_JOURNAL_CONNEXION`. Un ancien moteur peut l’ignorer. Le correctif 09 écrit cinq instants Unix en millisecondes pour chaque demande de diffusion authentifiée. Le numéro de connexion est un compteur local au processus. Une connexion refusée avant la demande de diffusion ne produit aucune de ces lignes.

| Phase | Point mesuré |
|---|---|
| `transport_accepte` | Acceptation de la socket TCP portant la demande HTTPS de diffusion. |
| `appairage_verifie` | Retour positif de la vérification du certificat client après la poignée de main TLS. |
| `demande` | Réception complète des en-têtes HTTP de lancement ou de reprise. |
| `ecran_pret` | Préparatifs du lancement terminés, juste avant le passage au serveur de diffusion. |
| `premiere_image_encodee` | Premier paquet vidéo encodé reçu par le fil d’envoi de cette session, avant son émission. |

Le journal du service contient déjà le démarrage du moteur et le moment où son API répond. `outils/mesurer-connexion.ps1 -Journal <service.log>` calcule les écarts entre les cinq phases. Les mesures de deux lancements du moteur sont séparées. Une tentative interrompue garde son état incomplet. Les mesures s’arrêtent côté serveur. Un client de test vérifie séparément la réception vidéo. Pour le futur moteur Punktfunk, ces mêmes événements pourront être produits par son adaptateur.

Le correctif 10 borne le journal du moteur en cours de diffusion. Le moteur écrit les marques de connexion dans le journal désigné par le service. Un verrou de fichier commun coordonne les écritures et la rotation entre les deux processus. Les sorties de diagnostic du moteur restent dans leur propre journal.

## Construire

- Outils : MSYS2 (UCRT64) avec les paquets de la tâche `moteur` de `.github/workflows/ci.yml` : GCC, CMake, Ninja, Boost, OpenSSL, Opus, libvpl, MinHook… Gratuits.
- `pwsh -File outils/construire-moteur.ps1 -Msys2 <dossier de MSYS2>` : clone le source (ou réutilise `target\moteur\source`), le remet à neuf au commit épinglé, applique renommage et correctifs, compile, assemble `target\engine`, puis vérifie : aucun nom interdit (ASCII et UTF-16) dans aucun fichier livré, aucun chemin de la machine, ressources Accio PC, seulement des DLL de Windows.
- Boost 1.89.0 est compilé depuis son source (empreinte épinglée par Sunshine) ; FFmpeg vient des binaires précompilés de `LizardByte/build-deps` (version épinglée par le sous-module).
- La compilation GitHub fait de même (tâche `moteur`) et publie le dossier dans l'artefact `moteur`, avec `construction.txt` (commit, correctifs, outils, empreinte).
- Les versions des outils de MSYS2 suivent leur dépôt, et l'exécutable change même d'une compilation à l'autre avec les mêmes outils (cause non cherchée). Son empreinte n'est donc pas épinglée ; le source, les correctifs et la recette, eux, sont figés.

## Changer de version de Sunshine

1. Nouveau commit et version dans `outils/construire-moteur.ps1`.
2. Relancer le script : le renommage est mécanique ; un correctif qui ne s'applique plus s'arrête avec une erreur, à refaire sur le nouveau source.
3. La vérification finale trouve tout nom nouveau : l'ajouter à `renommer-source.ps1`.
4. Essayer avec l'appli iPhone, puis mettre à jour `licences/moteur/SOURCE.md`.
