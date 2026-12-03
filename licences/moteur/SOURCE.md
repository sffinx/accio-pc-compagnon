# Moteur de streaming : licence et code source

`engine\accio-pc-moteur.exe` est un programme distinct du compagnon, sous licence **GPL-3.0** (`LICENCE-GPL-3.0.txt`, texte d'origine). C'est une version modifiée de **Sunshine**, de LizardByte (https://github.com/LizardByte/Sunshine), mention d'origine dans `NOTICE`.

## Code source exact

Le code source correspondant à l'exécutable livré se compose de :

1. **Sunshine v2026.914.233613**, commit `63d35f702ee9e362e43263742981836ec0710384`, avec les sous-modules épinglés par ce commit :
   - https://github.com/LizardByte/Sunshine/tree/63d35f702ee9e362e43263742981836ec0710384
   - FFmpeg précompilé par LizardByte, version `v2026.910.121303` de https://github.com/LizardByte/build-deps (source et recette dans ce dépôt, au même repère) ;
   - Boost 1.89.0 (https://github.com/boostorg/boost/releases/tag/boost-1.89.0).
2. **Nos modifications et la recette de compilation**, sous GPL-3.0, jointes à chaque version dans l'archive du source modifié du moteur :
   - `moteur/renommer-source.ps1` ;
   - `moteur/correctifs/*.patch` ;
   - `outils/construire-moteur.ps1` (options de compilation) ;
   - `ressources/accio-pc.ico` ;
   - le détail : `moteur/LISEZMOI.md`.

Chaque version publiée d'Accio PC joint aussi à sa page de téléchargement deux archives, pour que ce source reste disponible même si un dépôt d'origine disparaît :
- le source modifié du moteur ;
- `build-deps` au repère indiqué.

## Modifications

Modifié par Accio PC le 2026-12-03 :

- noms « Sunshine » et « Moonlight » remplacés dans les identifiants et les chaînes du programme. Messages, fenêtre, profil du pilote NVIDIA, certificat, variables `ACCIO_CLIENT_*` et états `ACCIO_SERVER_*` ;
- exécutable renommé `accio-pc-moteur.exe` ; ressources de version et icône d'Accio PC ;
- interface web, icône de notification et outils annexes retirés de la compilation ;
- test des encodeurs refait seulement quand les cartes graphiques changent, et non à chaque changement d'écran ;
- commande `--remove-nvprefs-profile`, qui retire le profil du pilote NVIDIA créé par le moteur (désinstallation) ;
- clé privée du certificat chiffrée par DPAPI avec la clé de la machine quand son fichier se termine par `.dpapi` : jamais écrite en clair.

## Réserves de la page juridique d'origine

- La GPL ne donne aucun droit sur les encodeurs vidéo inclus.
- Qui vend l'accès au moteur doit obtenir lui-même les licences de brevets des codecs. L'encodage passe par l'encodeur matériel de la carte graphique.

## Marque

Le nom « Accio PC », son logo et son icône ne sont concédés par aucune licence au titre du droit des marques (GPL-3.0, section 7 e). Une version modifiée du moteur ne peut pas les porter.
