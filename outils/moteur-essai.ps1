# Moteur d'essai pour le développement du compagnon : une copie du moteur construit
# (outils/construire-moteur.ps1, target\engine), dans le profil de l'utilisateur, sur ses propres
# ports, avec des identifiants aléatoires. Aucun droit d'administrateur, aucun service, rien de
# partagé avec un autre logiciel de streaming du PC. Le service d'essai, lui, lance target\engine
# avec la config qu'il écrit (essai-service) : ce moteur-ci sert aux essais sans droits.
#
#   pwsh -File outils/moteur-essai.ps1              prépare (première fois) et démarre
#   pwsh -File outils/moteur-essai.ps1 -Preparer    prépare seulement
#   pwsh -File outils/moteur-essai.ps1 -Arreter     arrête
#   pwsh -File outils/moteur-essai.ps1 -Supprimer   arrête et supprime la copie
#
# Sa clé est chiffrée par DPAPI (`cle.dpapi`), comme celle du moteur du service.
#
# Le premier lancement fait apparaître la question du pare-feu de Windows pour la copie de
# accio-pc-moteur.exe : « Annuler » suffit, les essais passent par la boucle locale (mais
# l'annuler crée des règles de blocage, retirées par `accio-pc essai-pare-feu installer`).
# Avec -BoucleLocale (à la préparation), il n'écoute que sur 127.0.0.1 : aucune question.

[CmdletBinding()]
param(
    [switch] $Preparer,
    [switch] $Arreter,
    [switch] $Supprimer,
    [switch] $BoucleLocale,
    [string] $Source = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target\engine'),
    [int] $Port = 51989
)

$ErrorActionPreference = 'Stop'
$dossier = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$exe = Join-Path $dossier 'accio-pc-moteur.exe'
$config = Join-Path $dossier 'config'
$conf = Join-Path $config 'moteur.conf'
$infos = Join-Path $dossier 'accio-essai.json'

function Stop-MoteurEssai {
    $p = Get-CimInstance Win32_Process -Filter "Name = 'accio-pc-moteur.exe'" | Where-Object { $_.ExecutablePath -eq $exe }
    foreach ($proc in $p) {
        Stop-Process -Id $proc.ProcessId -Force
        Write-Output "Moteur d'essai arrêté (processus $($proc.ProcessId))."
    }
}

if ($Arreter -or $Supprimer) {
    Stop-MoteurEssai
    if ($Supprimer -and (Test-Path $dossier)) {
        Start-Sleep -Milliseconds 500
        Remove-Item -Recurse -Force $dossier
        Write-Output "Copie supprimée : $dossier"
    }
    return
}

if (-not (Test-Path $exe)) {
    if (-not (Test-Path (Join-Path $Source 'accio-pc-moteur.exe'))) {
        throw "Moteur introuvable dans $Source (outils/construire-moteur.ps1)"
    }
    New-Item -ItemType Directory -Force $dossier | Out-Null
    Get-ChildItem $Source | Copy-Item -Destination $dossier -Recurse
    New-Item -ItemType Directory -Force $config | Out-Null
    # Mêmes noms de fichiers que la config écrite par le service (src/config_moteur.rs)
    @"
accio_name = Accio PC (essai)
port = $Port
origin_web_ui_allowed = pc
$(if ($BoucleLocale) { 'bind_address = 127.0.0.1' })
upnp = disabled
address_family = ipv4
lan_encryption_mode = 2
wan_encryption_mode = 2
min_log_level = info
file_apps = $config\applis.json
credentials_file = $config\acces.json
file_state = $config\etat.json
cert = $config\certificat.pem
pkey = $config\cle.dpapi
log_path = $config\moteur.log
"@ | Set-Content -Path $conf -Encoding utf8NoBOM
    '{"env":{},"apps":[{"name":"Bureau"}]}' | Set-Content -Path (Join-Path $config 'applis.json') -Encoding utf8NoBOM

    # Identifiants aléatoires, gardés dans le profil de l'utilisateur seulement
    $octets = [byte[]]::new(24)
    [Security.Cryptography.RandomNumberGenerator]::Fill($octets)
    $motDePasse = [Convert]::ToBase64String($octets).TrimEnd('=').Replace('+', 'A').Replace('/', 'B')
    $utilisateur = 'accio'
    $creds = Start-Process -FilePath $exe -ArgumentList "`"$conf`" --creds $utilisateur $motDePasse" -WorkingDirectory $dossier -WindowStyle Hidden -Wait -PassThru
    if ($creds.ExitCode -ne 0) { throw "accio-pc-moteur.exe --creds a échoué (code $($creds.ExitCode))" }
    [ordered]@{ port = $Port; utilisateur = $utilisateur; mot_de_passe = $motDePasse; config = $config } |
        ConvertTo-Json | Set-Content -Path $infos -Encoding utf8NoBOM
    Write-Output "Moteur d'essai préparé : $dossier (port $Port)"
}

if ($Preparer) { return }

$enMarche = Get-CimInstance Win32_Process -Filter "Name = 'accio-pc-moteur.exe'" | Where-Object { $_.ExecutablePath -eq $exe }
if ($enMarche) {
    Write-Output "Moteur d'essai déjà en marche (processus $($enMarche.ProcessId))."
    return
}
$p = Start-Process -FilePath $exe -ArgumentList "`"$conf`"" -WorkingDirectory $dossier -WindowStyle Hidden -PassThru
$portWeb = (Get-Content $infos -Raw | ConvertFrom-Json).port + 1
$limite = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $limite) {
    if (Get-NetTCPConnection -State Listen -LocalPort $portWeb -ErrorAction SilentlyContinue) {
        Write-Output "Moteur d'essai en marche (processus $($p.Id)), administration sur le port $portWeb"
        return
    }
    if ($p.HasExited) { throw "Le moteur d'essai s'est arrêté (code $($p.ExitCode)). Journal : $config\moteur.log" }
    Start-Sleep -Milliseconds 250
}
throw "Le moteur d'essai n'écoute pas sur $portWeb après 30 s. Journal : $config\moteur.log"
