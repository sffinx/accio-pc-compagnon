# Pilote d'écran virtuel d'Accio PC

Pilote IddCx en mode utilisateur (UMDF 2.25) : un écran qui n'existe pas, à la définition et à la fréquence de l'appareil connecté. Le moteur de streaming filme cet écran.

## Origine

- [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver), licence MIT (`LICENSE-amont`).
- Commit `d724496` du 2026-06-22 (dernier de `master`, après la version 25.7.23).
- Fichiers repris : dossier `Virtual Display Driver (HDR)/MttVDD/` et `Common/Include/AdapterOption.h`.

## Modifications

Chacune est marquée `Accio PC` dans le code.

| Quoi | Pourquoi |
|---|---|
| Tube de commande `\\.\pipe\AccioPCEcranVirtuel`, ouvert au système et aux administrateurs seulement (`D:P(A;;GA;;;SY)(A;;GA;;;BA)`), connexions par le réseau refusées (`PIPE_REJECT_REMOTE_CLIENTS`) | L'original l'ouvre à tout le monde (`D:(A;;GA;;;WD)`), réseau compris : n'importe quel programme pouvait ajouter des écrans, changer de carte graphique ou remplir le disque de journaux |
| Arrêt du tube par annulation de l'attente bloquante (`CancelSynchronousIo`), répétée jusqu'à l'arrêt du fil, au lieu d'une connexion au tube | L'hôte du pilote (LocalService) n'a plus le droit d'ouvrir le tube : l'original attendait alors 60 s à chaque arrêt du périphérique (désactivation, retrait) |
| Cache des périphériques Direct3D vidé au déchargement du pilote (`ReleaseDeviceCache`, appelé par `EvtDriverUnload`) | Gardé jusqu'à la destruction des variables statiques de la DLL, il était libéré sous le verrou du chargeur de Windows : interblocage. Windows tuait l'hôte du pilote au bout de 60 s à chaque désactivation d'un écran affiché (événements 10111 et 10120) |
| Indicateur de marche du tube remis à vrai au démarrage | Pilote rechargé dans le même hôte : le tube ne repartait pas |
| Tampon des commandes mis à zéro ; `SETGPU` sans nom refusé | Un paramètre absent lisait la pile ; `SETGPU` sans nom faisait planter l'hôte du pilote (`substr` hors limites) |
| Registre `HKLM\SOFTWARE\Accio PC\EcranVirtuel`, dossier par défaut `C:\ProgramData\Accio PC\EcranVirtuel` | Propres à Accio PC : pas de conflit avec un Virtual Display Driver installé à côté |
| Identifiant matériel `Root\AccioVDD`, DLL `AccioVDD.dll`, service UMDF `AccioVDD`, groupe `AccioVDDGroup` | Même raison |
| Nom de l'écran « Accio PC » (EDID, descripteur 0xFC, somme de contrôle recalculée), fabricant et nom du point de sortie « Accio PC » | Ce que Windows affiche dans ses réglages d'affichage |
| Identifiant d'écran `ACX0001` (EDID : fabricant `ACX`, produit 1, numéro de série 1), aussi imposé par `modifyEdid` | Windows range les réglages d'un écran sous cet identifiant. L'original, `MTT1337`, les aurait partagés avec un Virtual Display Driver installé à côté ; `MTT` est en plus attribué à Moore Threads. `ACX` était libre dans le registre des identifiants PNP (`pnp.ids` de hwdata) le 2026-12-02, sans y être enregistré pour Accio PC |
| DLL lancée depuis le magasin de pilotes (`DIRID 13`, `ServiceBinary=%13%\AccioVDD.dll`) au lieu d'une copie dans `drivers\UMDF` ; INF limité à Windows 11 (`NTamd64.10.0...22000`, exigé par InfVerif pour `DIRID 13`) | La copie hors du magasin faisait redémarrer par Windows tous les écrans virtuels du PC (Parsec, SudoVDA…), et demander un redémarrage si l'un d'eux était ouvert. Vérifié le 2026-12-02 : plus aucun, installation en 1,3 s au lieu de 6,9 s |
| INF en UTF-16 LE, service `WUDFRd` déclaré par `Include=WUDFRD.inf` / `Needs=WUDFRD.NT.Services` | InfVerif refuse l'UTF-8 dès qu'il y a un accent, et signalait le service déclaré à la main (avertissement 2084) |
| Copie de `vdd_settings.xml` après compilation retirée, chemins d'inclusion de l'original retirés | Le compagnon écrit lui-même les réglages ; ces chemins n'existent pas ici |

## Compiler

Prérequis : Visual Studio 2022, WDK 10.0.26100 et son composant Visual Studio (`Component.Microsoft.Windows.DriverKit`), bibliothèques Spectre (`Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre`) **et leur variante ATL** (`Microsoft.VisualStudio.Component.VC.ATL.Spectre`). Sans elle, l'édition des liens échoue sur `atls.lib` : le pilote utilise ATL (`atlbase.h`), et la configuration x64 active Spectre.

MSBuild **64 bits** obligatoire : le WDK 10.0.26100 ne fournit InfVerif qu'en 64 bits, et MSBuild 32 bits échoue sur `x86\InfVerif.dll`.

```
"C:\Program Files\Microsoft Visual Studio\2022\Community\MSBuild\Current\Bin\amd64\MSBuild.exe" AccioVDD.vcxproj /t:Rebuild /p:Configuration=Release /p:Platform=x64 /p:WindowsTargetPlatformVersion=10.0.26100.0 /p:SignMode=Off
```

Résultat : `x64\Release\AccioVDD\` (`AccioVDD.dll`, `AccioVDD.inf`, `acciovdd.cat`). Aucun avertissement.

## Signer

- Publication : SignPath Foundation signe la DLL et le catalogue compilés par GitHub Actions. Aucun certificat racine n'est ajouté chez l'utilisateur.
- Essais sur le PC de développement : certificat de développement d'un jour, ajouté aux magasins Root et TrustedPublisher de la machine le temps de l'essai, puis retiré.

## Reprendre une nouvelle version de l'original

1. Comparer le commit `d724496` à la nouvelle version, pour les fichiers repris seulement.
2. Reporter les changements utiles, en gardant chaque modification du tableau ci-dessus.
3. Recompiler sans avertissement, réessayer (`outils/essai-ecran-admin.ps1` : affichage, masquage en 1 à 2 s ; tube refusé sans droits), mettre à jour le commit cité ici.
