# Moteur d'essai pour le développement du compagnon : une copie de Sunshine, dans le profil de
# l'utilisateur, sur ses propres ports, avec des identifiants aléatoires. Aucun droit
# d'administrateur, aucun service, rien de partagé avec un Sunshine déjà installé.
#
#   pwsh -File outils/moteur-essai.ps1              prépare (première fois) et démarre
#   pwsh -File outils/moteur-essai.ps1 -Preparer    prépare seulement (le service d'essai le lancera)
#   pwsh -File outils/moteur-essai.ps1 -Arreter     arrête
#   pwsh -File outils/moteur-essai.ps1 -Supprimer   arrête et supprime la copie
#
# Le premier lancement fait apparaître la question du pare-feu de Windows pour la copie de
# sunshine.exe : « Annuler » suffit, les essais passent par la boucle locale.

[CmdletBinding()]
param(
    [switch] $Preparer,
    [switch] $Arreter,
    [switch] $Supprimer,
    [string] $Source = 'C:\Program Files\Sunshine',
    [int] $Port = 51989
)

$ErrorActionPreference = 'Stop'
$dossier = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$exe = Join-Path $dossier 'sunshine.exe'
$config = Join-Path $dossier 'config'
$infos = Join-Path $dossier 'accio-essai.json'

function Stop-MoteurEssai {
    $p = Get-CimInstance Win32_Process -Filter "Name = 'sunshine.exe'" | Where-Object { $_.ExecutablePath -eq $exe }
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
    if (-not (Test-Path (Join-Path $Source 'sunshine.exe'))) {
        throw "Sunshine introuvable dans $Source"
    }
    New-Item -ItemType Directory -Force $dossier | Out-Null
    # Le programme seulement : ni la config, ni les identifiants, ni les appareils de l'original
    Get-ChildItem $Source | Where-Object { $_.Name -notin @('config', 'logs') } | Copy-Item -Destination $dossier -Recurse
    New-Item -ItemType Directory -Force $config | Out-Null
    @"
sunshine_name = Accio PC (essai)
port = $Port
origin_web_ui_allowed = pc
upnp = disabled
address_family = ipv4
lan_encryption_mode = 2
wan_encryption_mode = 2
min_log_level = info
"@ | Set-Content -Path (Join-Path $config 'sunshine.conf') -Encoding utf8
    '{"env":{},"apps":[{"name":"Desktop","image-path":"desktop.png"}]}' | Set-Content -Path (Join-Path $config 'apps.json') -Encoding utf8

    # Identifiants aléatoires, gardés dans le profil de l'utilisateur seulement
    $octets = [byte[]]::new(24)
    [Security.Cryptography.RandomNumberGenerator]::Fill($octets)
    $motDePasse = [Convert]::ToBase64String($octets).TrimEnd('=').Replace('+', 'A').Replace('/', 'B')
    $utilisateur = 'accio'
    $creds = Start-Process -FilePath $exe -ArgumentList "--creds $utilisateur $motDePasse" -WorkingDirectory $dossier -WindowStyle Hidden -Wait -PassThru
    if ($creds.ExitCode -ne 0) { throw "sunshine.exe --creds a échoué (code $($creds.ExitCode))" }
    [ordered]@{ port = $Port; utilisateur = $utilisateur; mot_de_passe = $motDePasse; config = $config } |
        ConvertTo-Json | Set-Content -Path $infos -Encoding utf8
    Write-Output "Moteur d'essai préparé : $dossier (port $Port)"
}

if ($Preparer) { return }

$enMarche = Get-CimInstance Win32_Process -Filter "Name = 'sunshine.exe'" | Where-Object { $_.ExecutablePath -eq $exe }
if ($enMarche) {
    Write-Output "Moteur d'essai déjà en marche (processus $($enMarche.ProcessId))."
    return
}
$p = Start-Process -FilePath $exe -WorkingDirectory $dossier -WindowStyle Hidden -PassThru
$portWeb = (Get-Content $infos -Raw | ConvertFrom-Json).port + 1
$limite = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $limite) {
    if (Get-NetTCPConnection -State Listen -LocalPort $portWeb -ErrorAction SilentlyContinue) {
        Write-Output "Moteur d'essai en marche (processus $($p.Id)), interface sur https://localhost:$portWeb"
        return
    }
    if ($p.HasExited) { throw "Le moteur d'essai s'est arrêté (code $($p.ExitCode)). Journal : $config\sunshine.log" }
    Start-Sleep -Milliseconds 250
}
throw "Le moteur d'essai n'écoute pas sur $portWeb après 30 s. Journal : $config\sunshine.log"
