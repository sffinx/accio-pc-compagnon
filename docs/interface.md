# Interface du compagnon Windows

## Séparation des rôles

- `interface/src/contrat.rs` décrit les états, les commandes et les consentements. Les composants visuels sous `interface/ui` affichent cet état. La simulation et le banc de rendu sont réservés au développement.
- `accio-pc-bureau.exe` ouvre la fenêtre du compte et son icône. `--associer` ouvre le parcours d’association lorsque le service est disponible. L’état réel arrive du canal de la console. L’ouverture du navigateur est limitée au lien de connexion du fournisseur après une action de l’utilisateur. Le rapport du bureau est local.
- Une seule fenêtre du bureau par session Windows. Au second lancement, un signal ramène la fenêtre existante. Les assistants restent indépendants. Pendant la maintenance, l’assistant du compte demande la fermeture de l’interface installée via un événement lié à son processus. Il vérifie le chemin de l’exécutable et la session avant le signal.
- À la première installation, l’entrée de démarrage de l’icône est inscrite dans le compte courant. La mise à niveau respecte un démarrage désactivé. Les autres entrées restent intactes. En cas de service injoignable, Réparer et Désinstaller peuvent ouvrir la copie de maintenance du compte après contrôle de son empreinte.
- `outils/alpha/Installateur.cs` pilote les fenêtres par des tubes anonymes hérités. Le processus du compte vérifie les empreintes des exécutables intégrés. L’assistant recueille l’accord pour le certificat du pilote et ses renouvellements signés. La politique de contrôle des applications reste un choix séparé, sans activation par défaut.
- L’action élevée reçoit un ordre fermé et l’empreinte publique prévue par l’assembleur. Elle extrait sa propre copie dans Program Files, vérifie le paquet et ne s’occupe que du système. La copie du compte, les préférences et l’entrée de désinstallation appartiennent au processus initial. Si la copie échoue, `reprendre-profil` ne relance pas l’action élevée. Un marqueur du compte indique une interruption au prochain lancement, sans autoriser une opération.
- La fenêtre de retrait demande une confirmation. La conservation des associations et réglages se choisit avant le retrait. Une session active diffère la maintenance. Le profil de diffusion et le verrou de session du moteur sont vérifiés en plus du verrou du service.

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
