# Renomme Sunshine et Moonlight dans le code du moteur avant sa compilation : aucun de ces noms
# ne doit rester dans l'exécutable (messages, noms de classes gardés pour les exceptions,
# fenêtre cachée, profil du pilote NVIDIA, certificat, variables d'environnement, valeurs du
# protocole). Lancé par outils/construire-moteur.ps1 sur une copie du source au commit épinglé.
#
#   pwsh -File moteur/renommer-source.ps1 -Source <dossier du source>
#
# Transformation mécanique, fichier par fichier dans src\ (C, C++, Objective-C) :
#   - commentaires : inchangés (ils n'entrent pas dans l'exécutable) ;
#   - code : identifiants « Sunshine » → « Accio », « sunshine » → « accio » ; les macros en
#     capitales (SUNSHINE_…) restent, CMake les définit et elles n'entrent pas dans l'exécutable ;
#   - chaînes : d'abord les cas particuliers ci-dessous, puis « SUNSHINE » → « ACCIO »,
#     « Sunshine » → « Accio PC », « sunshine » → « accio », « Moonlight » → « the client »,
#     « moonlight » → « client ».
# Le fichier de ressources de Windows (windows.rc) est réécrit par un correctif à part
# (moteur/correctifs). La vérification finale cherche ces noms dans l'exécutable produit.

[CmdletBinding()]
param([Parameter(Mandatory)][string] $Source)

$ErrorActionPreference = 'Stop'

# Cas particuliers dans les chaînes, appliqués d'abord, dans cet ordre (paires : les tables de
# PowerShell ignorent la casse des clés)
$particuliers = @(
    # Profil du pilote NVIDIA : nom du profil et programme auquel il s'applique
    @('SunshineStream', 'Accio PC'),
    @('sunshine.exe', 'accio-pc-moteur.exe'),
    @('Sunshine.exe', 'accio-pc-moteur.exe'),
    @('SunshineSessionMonitorClass', 'AccioSessionMonitorClass'),
    @('SunshineService', 'AccioPC'),
    # Certificat et domaine d'authentification de l'interface d'administration
    @('Sunshine Gamestream Host', 'Accio PC'),
    @('Moonlight-qt', 'the client'),
    @('https://docs.lizardbyte.dev/projects/sunshine/latest/md_docs_2configuration.html#csrf_allowed_origins', 'the engine documentation (csrf_allowed_origins)')
)
$generiques = @(
    @('SUNSHINE', 'ACCIO'),
    @('Sunshine', 'Accio PC'),
    @('sunshine', 'accio'),
    @('Moonlight', 'the client'),
    @('moonlight', 'client')
)

# Commentaires, chaînes brutes, chaînes et caractères ; le reste est du code
$jetons = [regex]::new(
    '(?<commentaire>//[^\n]*|/\*.*?\*/)' +
    '|(?<brute>R"(?<d>[^(\s"\\]{0,16})\(.*?\)\k<d>")' +
    '|(?<chaine>"(?:[^"\\\n]|\\.)*")' +
    "|(?<caractere>'(?:[^'\\\n]|\\.)*')",
    [Text.RegularExpressions.RegexOptions]::Singleline)

function Convert-Chaine([string] $texte) {
    foreach ($paire in $particuliers + $generiques) { $texte = $texte.Replace($paire[0], $paire[1]) }
    $texte
}

function Convert-Code([string] $texte) {
    $texte.Replace('Sunshine', 'Accio').Replace('sunshine', 'accio')
}

$racine = Join-Path $Source 'src'
$fichiers = Get-ChildItem $racine -Recurse -File -Include '*.c', '*.cpp', '*.cu', '*.h', '*.hpp', '*.m', '*.mm'
$modifies = 0
foreach ($f in $fichiers) {
    $avant = [IO.File]::ReadAllText($f.FullName)
    $sortie = [Text.StringBuilder]::new($avant.Length)
    $position = 0
    foreach ($m in $jetons.Matches($avant)) {
        [void]$sortie.Append((Convert-Code $avant.Substring($position, $m.Index - $position)))
        if ($m.Groups['commentaire'].Success) {
            [void]$sortie.Append($m.Value)
        }
        else {
            [void]$sortie.Append((Convert-Chaine $m.Value))
        }
        $position = $m.Index + $m.Length
    }
    [void]$sortie.Append((Convert-Code $avant.Substring($position)))
    $apres = $sortie.ToString()
    if ($apres -ne $avant) {
        # Même encodage (UTF-8 sans BOM, comme le dépôt d'origine) et mêmes fins de ligne
        [IO.File]::WriteAllText($f.FullName, $apres, [Text.UTF8Encoding]::new($false))
        $modifies++
    }
}
Write-Output "Noms renommés dans $modifies fichiers sur $($fichiers.Count)"
