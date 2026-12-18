# Accio PC, compagnon PC

Le logiciel PC de l'appli iPhone Accio PC : il installe, configure et surveille tout ce qu'il faut pour utiliser son PC depuis son iPhone, chez soi et partout.

**Alpha privée en cours de validation.** Les artefacts de référence sont compilés sur GitHub.

- Windows 11, x64.
- Écrit en Rust ; accès partout par Tailscale intégré (Go).
- Compagnon propriétaire (`LICENSE`). Moteur Punktfunk sous MIT (`moteur-natif/LICENSE-MIT`), pilote AccioVDD et dépendances sous leurs licences respectives.
- Client iOS et iPadOS : [accio-pc-ios](https://github.com/sffinx/accio-pc-ios).

## Première connexion

Utilisez l’installateur transmis pour l’alpha privée. Une fois l’installation terminée,
activez le PC si nécessaire. Sur le même réseau, choisissez **Associer un appareil**
et ouvrez Accio PC sur l’iPhone ou l’iPad. Scannez le QR code ou saisissez les
12 caractères affichés à côté. Une fois le nom du PC confirmé, choisissez **Se connecter**.
Vous pouvez ensuite lancer votre jeu depuis le bureau Windows.

Pour préparer la page de téléchargement privée, l’option `-AvecPage` de
`outils/assembler-installateur-alpha.ps1` crée un fichier HTML à côté de l’EXE vérifié.
Conservez les deux fichiers ensemble, avec leurs noms d’origine. La page indique
l’empreinte de l’installateur, le lien SideStore et les étapes de la première connexion.
Elle ne contient aucun code de licence et l’assemblage ne publie rien.

## Compiler

```
cargo build --release
target\release\accio-pc.exe materiel
```

Le moteur épinglé se compile avec `outils/construire-moteur.ps1`. Le paquet natif contient
`punktfunk-host.exe` et `punktfunk-capture-worker.exe`. Les anciens essais de laboratoire
qui attendent un autre exécutable ne valident pas ce paquet.
