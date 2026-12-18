# Interface du compagnon Windows

## Séparation des rôles

- `interface/src/contrat.rs` décrit les états, les commandes et les consentements. Les composants visuels sous `interface/ui` affichent cet état. La simulation et le banc de rendu sont réservés au développement.
- `accio-pc-bureau.exe` ouvre la fenêtre du compte et son icône. `--associer` ouvre le parcours d’association lorsque le service est disponible. L’état réel arrive du canal de la console. L’ouverture du navigateur est limitée au lien de connexion du fournisseur après une action de l’utilisateur. Le rapport du bureau est local.
- Une seule fenêtre du bureau par session Windows. Au second lancement, un signal ramène la fenêtre existante. Les assistants restent indépendants. Pendant la maintenance, l’assistant du compte demande la fermeture de l’interface installée via un événement lié à son processus. Il vérifie le chemin de l’exécutable et la session avant le signal.
- Le raccourci Accio PC du menu Démarrer lance la fenêtre du compte sans argument. L’installation et la synchronisation du compte le créent s’il manque. Le retrait vérifie la cible, la description et les arguments avant de supprimer le lien.
- Avec l’icône de notification, la croix masque la fenêtre. « Quitter Accio PC… » affiche une confirmation sur le PC. En session, « Terminer et quitter » vérifie le nom de l’appareil, demande la fin de session au service puis attend la confirmation de la restauration et un état sans session. Une erreur laisse la fenêtre ouverte. Le service reste disponible pour les connexions suivantes. « Mettre en pause » suspend les connexions.
- À la première installation, l’entrée de démarrage de l’icône est inscrite dans le compte courant. La mise à niveau respecte un démarrage désactivé. Le réglage est relu dans l’entrée du compte Windows, y compris au retour dans les réglages. Le service peut enregistrer le dernier choix mais un événement du service ne remplace jamais celui d’un autre compte. Les autres entrées restent intactes. En cas de service injoignable, Réparer et Désinstaller peuvent ouvrir la copie de maintenance du compte après contrôle de son empreinte.
- `outils/alpha/Installateur.cs` pilote les fenêtres par des tubes anonymes hérités. Le processus du compte vérifie les empreintes des exécutables intégrés. L’assistant recueille l’accord pour le certificat du pilote et ses renouvellements signés. La politique de contrôle des applications reste un choix séparé, sans activation par défaut.
- L’action élevée reçoit un ordre fermé et l’empreinte publique prévue par l’assembleur. Elle extrait sa propre copie dans Program Files, vérifie le paquet et ne s’occupe que du système. La copie du compte, les préférences et l’entrée de désinstallation appartiennent au processus initial. Si la copie échoue, `reprendre-profil` ne relance pas l’action élevée. Un marqueur du compte indique une interruption au prochain lancement, sans autoriser une opération.
- La fenêtre de retrait demande une confirmation. Une annulation laisse le bureau ouvert. L’assistant demande sa fermeture lorsque le système a accepté la maintenance et que la copie du compte doit être modifiée. La conservation des associations et réglages se choisit avant le retrait. Une session active diffère la maintenance. Le profil de diffusion et le verrou de session du moteur sont vérifiés en plus du verrou du service.

## Retrait depuis Paramètres

L’exécutable inscrit dans Windows ouvre une copie temporaire contrôlée par empreinte. Tant que la partie système n’a pas abouti, il reste chargé et efface cette copie à la fermeture de l’assistant. Si Windows demande de redémarrer, le choix de conservation est mémorisé. Une nouvelle confirmation est nécessaire pour reprendre après le redémarrage. Le marqueur du profil ne donne aucun droit.

Après le retrait du service et des pilotes gérés, le lanceur doit quitter avant que le compte puisse retirer sa propre entrée et son programme de maintenance. L’assistant confie alors la suppression de sa copie à `FinRetrait`, intégré au même EXE. Cet auxiliaire sans élévation vérifie la session, le processus, le nom attendu et l’empreinte échangée avec l’assistant. Il maintient le fichier ouvert jusqu’à la fin du processus. Aucun chemin du profil ne passe au programme élevé.

L’auxiliaire est créé sans écrasement dans Program Files. Seul ce petit fichier est inscrit pour suppression au prochain démarrage par [MoveFileEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw). Il ne s’exécute pas au démarrage. Aucun redémarrage n’est imposé pour le supprimer.

## Mise à jour du service et du bureau

Le reçu hybride rend immédiatement applicable la version minimale signée. Une coupure laisse le minimum en vigueur. Le bouton de reprise relance la recherche tant que le répertoire final du paquet est absent. Le service vérifie le contenu avant de changer de version.

Le service annonce la séquence du compte seulement après la fin de la transaction. Le bureau installé vérifie la version dans le dossier protégé de Windows. Une session, une association, un téléchargement ou une intervention de l’assistant diffèrent la copie. Si le bureau doit être remplacé, la version protégée attend sa fermeture et interroge à nouveau le service. Elle reconstruit le dossier du compte sans élévation et relance le bureau visible ou réduit suivant son état. Une copie modifiée ou une version antérieure est refusée.

L’EXE de maintenance reste celui de l’installation jusqu’au prochain passage d’un installateur signé par le projet. Un paquet sans source HTTPS se met à niveau par un nouvel EXE.

## Développement

Depuis la racine du dépôt avec la version de Rust épinglée, pour que Cargo charge la liaison statique du runtime Windows.

```powershell
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
./outils/verifier-licences.ps1
./outils/verifier-interface.ps1
cargo build --release --locked
./outils/verifier-noms.ps1 -Chemins target/release/accio-pc.exe,target/release/accio-pc-bureau.exe
```

Aperçu sans service et sans élévation dans un dossier de contrôle hors du dépôt.

```powershell
cargo run --locked -p accio-pc-interface --bin accio-pc-apercu -- --installateur
cargo run --locked -p accio-pc-interface --bin accio-pc-apercu -- --images "$env:TEMP\Accio-rendus" --echelles 1,1.5,2
```

## Diffusion

L’interface est prévue sous [Slint Individual](https://slint.dev/pricing), pour une personne physique qui travaille pour son propre compte. Vérifier les droits de développement et de distribution de la version utilisée sur le compte du titulaire. Réexaminer ce choix si une entreprise reprend le projet. Aucun crédit ni logo dans les fenêtres. Garder les avis imposés dans les fichiers de licence et les avis des sources tierces intacts.

Passer l’interface à `preparer-paquet.ps1` avec `-Interface` avant la signature hybride. L’assembleur refuse une interface absente du manifeste signé. Ne pas livrer l’exécutable d’aperçu. Le contrôle de licence inspecte les métadonnées des dépendances. Il ne prouve ni le droit du titulaire ni l’exhaustivité des notices du paquet.

Le cycle complet reste à éprouver sur une session interactive Windows. Rejouer installation, réparation, mise à niveau et retrait avec les deux choix de conservation, sur profil neuf puis conservé. Vérifier sur l’appareil associé la reprise, l’accès partout, le son et l’affichage. Vérifier la signature du catalogue, les pilotes et l’inventaire après restauration. Une capture de la simulation ne tient pas lieu de résultat d’installation.
