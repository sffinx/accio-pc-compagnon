# Moteur natif en cours d’intégration

Punktfunk est un programme distinct du compagnon propriétaire. Les portions
amont de `accio.patch` sont sous la licence MIT jointe ; les notices de ses
dépendances restent dans le source préparé. Révision et empreinte du patch
sont fixées dans `source.json`, identiques à celles du client iOS.

GitHub Actions construit le moteur et son processus de capture avec le runtime
C statique. Cet artefact de validation n’est pas encore incorporé à l’installateur.
Le service courant conserve son moteur jusqu’à la validation du parcours complet.
