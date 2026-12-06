# Construit le moteur de streaming embarqué d'Accio PC depuis le source : un dossier « engine »
# prêt à embarquer (Program Files\Accio PC\engine). Sans droits d'administrateur. Lancé aussi
# par la compilation GitHub (tâche « moteur »).
#
#   pwsh -File outils/construire-moteur.ps1 [-Msys2 <dossier de MSYS2>] [-Travail <dossier>]
#                                           [-Sortie <dossier>]
#
# Le moteur est Sunshine v2026.914.233613 (GPL-3.0), la version de l'appli iPhone, compilé avec
# tous les noms « Sunshine » et « Moonlight » remplacés : aucun ne reste dans ce qui est livré,
# ni dans les messages, ni dans les fenêtres cachées, ni dans le profil du pilote NVIDIA, ni dans
# le certificat. Détail et raisons : moteur/LISEZMOI.md.
#
# Étapes, chacune vérifiée :
#   1. source au commit épinglé (sous-modules compris, épinglés par ce commit), remis à neuf ;
#   2. noms remplacés (moteur/renommer-source.ps1), puis correctifs (moteur/correctifs) ;
#   3. compilation dans MSYS2 UCRT64 (GCC, CMake, Ninja), sans interface web ni icône de
#      notification ; chemins de compilation retirés de l'exécutable, horodatage PE à zéro ;
#   4. assemblage : exécutable sans symboles, shaders de capture, image par défaut des applis,
#      zlib1.dll comme le paquet d'origine ;
#   5. vérifications : aucun nom « Sunshine » ni « Moonlight » (ASCII et UTF-16) dans aucun
#      fichier livré, aucun chemin de la machine de compilation, ressources Accio PC, seulement
#      des DLL de Windows importées.
# Le dossier de travail garde le source et la compilation : une nouvelle construction ne
# recompile que ce qui a changé. Rien de tout cela n'est commité.

[CmdletBinding()]
param(
    [string] $Msys2 = 'C:\msys64',
    [string] $Travail = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target\moteur'),
    [string] $Sortie = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target\engine')
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$depot = Split-Path $PSScriptRoot -Parent

$amont = Get-Content -Raw -LiteralPath (Join-Path $depot 'moteur/amont.json') | ConvertFrom-Json
$version = $amont.version
$commit = $amont.commit
if ($amont.depot -notmatch '^[A-Za-z0-9_-]+/[A-Za-z0-9_.-]+$' -or
    $version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or $commit -cnotmatch '^[0-9a-f]{40}$') {
    throw 'Référence du moteur amont invalide.'
}
$depotSource = "https://github.com/$($amont.depot).git"
$icone = Join-Path $depot 'ressources\accio-pc.ico'
$correctifs = @(Get-ChildItem (Join-Path $depot 'moteur\correctifs') -Filter '*.patch' | Sort-Object Name)
$ressources = [ordered]@{
    FileDescription  = 'Accio PC - diffusion'
    ProductName      = 'Accio PC'
    CompanyName      = 'Accio PC'
    LegalCopyright   = 'Licence GPL-3.0, voir licences\moteur'
    OriginalFilename = 'accio-pc-moteur.exe'
    InternalName     = 'accio-pc-moteur'
}

$bash = Join-Path $Msys2 'usr\bin\bash.exe'
if (-not (Test-Path $bash)) { throw "MSYS2 introuvable : $Msys2 (paramètre -Msys2)" }
$source = Join-Path $Travail 'source'
$compilation = Join-Path $Travail 'build'
New-Item -ItemType Directory -Force $Travail | Out-Null

# Chemins longs (les sous-modules imbriqués dépassent 260 caractères) ; fins de ligne du dépôt
# d'origine (LF) : les correctifs ne s'appliqueraient pas sur des fichiers convertis en CRLF
function Invoke-Git([string[]] $arguments) {
    & git -c core.longpaths=true -c core.autocrlf=false -C $source @arguments
    if ($LASTEXITCODE -ne 0) { throw "git $($arguments -join ' ') : code $LASTEXITCODE" }
}

# 1. Source au commit épinglé, remis à neuf (sous-modules compris)
if (-not (Test-Path (Join-Path $source '.git'))) {
    & git -c core.longpaths=true -c core.autocrlf=false clone --quiet --branch "v$version" --recurse-submodules --shallow-submodules --depth 1 $depotSource $source
    if ($LASTEXITCODE -ne 0) { throw "Clonage du source impossible (code $LASTEXITCODE)" }
}
Invoke-Git @('checkout', '--quiet', '--force', '--detach', $commit)
Invoke-Git @('reset', '--quiet', '--hard', $commit)
Invoke-Git @('clean', '--quiet', '-fdx')
Invoke-Git @('submodule', '--quiet', 'update', '--init', '--recursive', '--force')
Invoke-Git @('submodule', '--quiet', 'foreach', '--recursive', 'git reset --quiet --hard && git clean --quiet -fdx')
$obtenu = (& git -C $source rev-parse HEAD).Trim()
if ($obtenu -ne $commit) { throw "Source au commit $obtenu au lieu de $commit" }
Write-Output "Source : Sunshine v$version, commit $commit"

# 2. Noms remplacés, puis correctifs
& pwsh -NoProfile -File (Join-Path $depot 'moteur\renommer-source.ps1') -Source $source
if ($LASTEXITCODE -ne 0) { throw 'Renommage impossible' }
foreach ($c in $correctifs) {
    Invoke-Git @('apply', '--whitespace=nowarn', $c.FullName)
    Write-Output "Correctif appliqué : $($c.Name)"
}

# 3. Compilation dans MSYS2 UCRT64. Version donnée comme le fait la compilation d'origine
# (sinon elle serait lue dans Git, ici détaché et modifié)
function ConvertTo-Unix([string] $chemin) { $chemin.Replace('\', '/') }
$srcU = ConvertTo-Unix $source
$bldU = ConvertTo-Unix $compilation
# Chemins de la machine retirés de l'exécutable : source, compilation et en-têtes de MSYS2
$msysU = ConvertTo-Unix (Resolve-Path $Msys2).Path
$carte = "-ffile-prefix-map=$srcU=. -ffile-prefix-map=$bldU=build -ffile-prefix-map=$msysU=msys64"
$script = @"
set -euo pipefail
for outil in cmake ninja gcc strip objdump; do
  command -v `$outil >/dev/null || { echo "MSYS2 : `$outil absent (voir moteur/LISEZMOI.md)"; exit 3; }
done
export BRANCH=master BUILD_VERSION=$version COMMIT=$commit
cmake -B '$bldU' -G Ninja -S '$srcU' \
  -DCMAKE_BUILD_TYPE=RelWithDebInfo \
  -DBUILD_DOCS=OFF -DBUILD_TESTS=OFF -DBUILD_WERROR=OFF \
  -DSUNSHINE_ENABLE_TRAY=OFF \
  -DSUNSHINE_ASSETS_DIR=assets \
  -DSUNSHINE_ICON_PATH='$(ConvertTo-Unix $icone)' \
  -DSUNSHINE_PUBLISHER_NAME='Accio PC' \
  -DSUNSHINE_PUBLISHER_WEBSITE='https://github.com/sffinx/accio-pc-compagnon' \
  -DSUNSHINE_PUBLISHER_ISSUE_URL='https://github.com/sffinx/accio-pc-compagnon/issues' \
  -DCMAKE_C_FLAGS='$carte' -DCMAKE_CXX_FLAGS='$carte' \
  -DCMAKE_EXE_LINKER_FLAGS='-Wl,--no-insert-timestamp'
ninja -C '$bldU' sunshine
gcc --version | head -1
cmake --version | head -1
"@
$fichierScript = Join-Path $Travail 'compiler.sh'
[IO.File]::WriteAllText($fichierScript, $script.Replace("`r`n", "`n"), [Text.UTF8Encoding]::new($false))
$env:MSYSTEM = 'UCRT64'
$env:CHERE_INVOKING = '1'
$env:MSYS2_PATH_TYPE = 'minimal'
$journal = Join-Path $Travail 'compilation.log'
& $bash -lc "bash '$(ConvertTo-Unix $fichierScript)' > '$(ConvertTo-Unix $journal)' 2>&1"
$code = $LASTEXITCODE
if ($code -ne 0) {
    Get-Content $journal -Tail 40 | ForEach-Object { Write-Output $_ }
    throw "Compilation impossible (code $code), journal : $journal"
}
$outils = @(Get-Content $journal -Tail 2)

# 4. Assemblage dans un dossier neuf, puis remplacement de la sortie
$engine = Join-Path $Travail 'engine'
if (Test-Path $engine) { Remove-Item $engine -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $engine 'assets') | Out-Null
$exe = Join-Path $engine 'accio-pc-moteur.exe'
& $bash -lc "strip --strip-all -o '$(ConvertTo-Unix $exe)' '$bldU/accio-pc-moteur.exe'"
if ($LASTEXITCODE -ne 0) { throw 'strip a échoué' }
# Ressources prises dans le source (l'empaquetage de CMake, qui les copiait, est retiré)
Copy-Item (Join-Path $source 'src_assets\common\assets\box.png') (Join-Path $engine 'assets')
Copy-Item (Join-Path $source 'src_assets\windows\assets\shaders') (Join-Path $engine 'assets') -Recurse
# Comme le paquet d'origine : OpenSSL charge zlib1.dll à la demande ; livrée à côté, aucune autre
# n'est prise ailleurs
Copy-Item (Join-Path $Msys2 'ucrt64\bin\zlib1.dll') $engine

# 5. Vérifications
# Noms interdits, et tout chemin de la machine de compilation (profil, source, MSYS2)
$machine = @('[A-Z]:[/\\]Users[/\\]',[regex]::Escape($srcU), [regex]::Escape($bldU), [regex]::Escape($msysU))
if ($env:USERNAME) { $machine += [regex]::Escape($env:USERNAME) }
& (Join-Path $PSScriptRoot 'verifier-noms.ps1') -Chemins $engine -Autres $machine
$infos = (Get-Item $exe).VersionInfo
foreach ($cle in $ressources.Keys) {
    if ($infos.$cle -ne $ressources[$cle]) { throw "Ressource $cle : « $($infos.$cle) » au lieu de « $($ressources[$cle]) »" }
}
if ($infos.FileVersion -ne $version) { throw "Version inattendue : $($infos.FileVersion)" }
$dll = @(& $bash -lc "objdump -p '$(ConvertTo-Unix $exe)'" | Select-String 'DLL Name: (.+)$' | ForEach-Object { $_.Matches[0].Groups[1].Value.Trim() })
$horsWindows = @($dll | Where-Object { $_ -notmatch '^(api|ext)-ms-win-' -and -not (Test-Path (Join-Path "$env:SystemRoot\System32" $_)) })
if ($horsWindows) { throw "DLL hors de Windows importées : $($horsWindows -join ', ')" }

if (Test-Path $Sortie) { Remove-Item $Sortie -Recurse -Force }
New-Item -ItemType Directory -Force (Split-Path $Sortie -Parent) | Out-Null
Move-Item $engine $Sortie

$fichiers = @(Get-ChildItem $Sortie -Recurse -File)
$racineSortie = (Get-Item -LiteralPath $Sortie).FullName
$relatifs = @($fichiers | ForEach-Object {
    [IO.Path]::GetRelativePath($racineSortie, $_.FullName).Replace('\', '/')
} | Sort-Object -CaseSensitive -Culture en-US)
ConvertTo-Json -InputObject $relatifs -Compress |
    Set-Content -LiteralPath (Join-Path $Sortie 'fichiers-moteur.json') -Encoding utf8 -NoNewline
'{"profil_nvidia":true,"coordination_diffusion":true}' | Set-Content -LiteralPath (Join-Path $Sortie 'installation-moteur.json') -Encoding utf8 -NoNewline
$empreinte = (Get-FileHash (Join-Path $Sortie 'accio-pc-moteur.exe') -Algorithm SHA256).Hash
$rapport = @(
    "Moteur Accio PC : Sunshine v$version (commit $commit), noms remplacés"
    "Correctifs : $(($correctifs | ForEach-Object { '{0} ({1})' -f $_.Name, (Get-FileHash $_.FullName -Algorithm SHA256).Hash.Substring(0, 16) }) -join ', ')"
    "Outils : $($outils -join ' ; ')"
    "accio-pc-moteur.exe : SHA-256 $empreinte, $($dll.Count) DLL de Windows importées"
    ('Fichiers : {0}, {1:N1} Mo' -f $fichiers.Count, (($fichiers | Measure-Object Length -Sum).Sum / 1MB))
)
$rapport | Set-Content (Join-Path $Travail 'construction.txt') -Encoding utf8
$rapport | ForEach-Object { Write-Output $_ }
Write-Output "Moteur construit : $Sortie"
