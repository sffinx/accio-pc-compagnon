# Essai des modes de l'écran du PC pendant une session (droits d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build ; pilote compilé (voir pilote/ecran-virtuel/LISEZMOI.md).
#
# Puis, élevé et fenêtre cachée (voir AGENTS.md) :
#   pwsh -File outils/essai-modes-admin.ps1
#
# Ce qu'il fait et vérifie, sans moteur ni flux (les commandes de session sont lancées comme le
# moteur les lancerait, avec SUNSHINE_CLIENT_NAME et le mode choisi pour cet appareil) :
#   - relevé de l'écran (`ecran-etat`) : pilote, écrans du PC, définition, modes possibles ;
#   - miroir : trois façons de le demander à Windows, résultat noté (essai qui a décidé du mode
#     « Même image ») ;
#   - chaque mode (eteint, cote, telquel, meme en 2796 × 1290 ; puis meme en 1920 × 1080, eteint,
#     meme, cote, chacun juste après une session Même image) : disposition pendant 5 s, puis fin
#     de session et retour à la disposition d'avant ;
#   - tout est retiré (pilote, certificat, réglages), événements de l'hôte du pilote relevés.
# L'écran du PC s'éteint quelques secondes pendant l'essai. Si un autre écran virtuel est allumé
# (session d'un autre logiciel), l'essai attend 5 min qu'il s'éteigne, puis s'annule ; s'il
# s'allume pendant l'essai, l'essai s'arrête et range.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-modes-<date>.txt

#Requires -RunAsAdministrator
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$paquet = Join-Path $depot 'pilote\ecran-virtuel\x64\Release\AccioVDD'
$reglagesEcran = Join-Path $env:ProgramData 'Accio PC\EcranVirtuel'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-modes-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"
$appareil = 'Essai modes'
. (Join-Path $PSScriptRoot 'commun-essais.ps1')

foreach ($requis in $exe, (Join-Path $paquet 'AccioVDD.dll'), (Join-Path $paquet 'AccioVDD.inf'), (Join-Path $paquet 'acciovdd.cat')) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Measure-Etape([string] $etape, [string[]] $arguments, [switch] $Tolerer) {
    $t = Get-Date
    $r = Invoke-AccioPC $exe $arguments 90
    Write-Note ('{0} : {1} (code {2}, {3:N1} s)' -f $etape, $r.Sortie, $(if ($null -eq $r.Code) { 'aucun' } else { $r.Code }), ((Get-Date) - $t).TotalSeconds)
    if ($r.Code -ne 0 -and -not $Tolerer) { throw "$etape impossible" }
    $r
}
function Wait-Condition([scriptblock] $condition, [int] $secondes) {
    $fin = (Get-Date).AddSeconds($secondes)
    while ((Get-Date) -lt $fin) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    [bool](& $condition)
}
function Get-Disposition { @(& $exe essai-ecran disposition 2>&1 | ForEach-Object { "$_" }) }
function Get-AutresVirtuels {
    @(& $exe essai-ecran lister 2>$null | Where-Object { $_ -match '\|\s*(Root\\[^|]+?)\s*\|\s*branché\s*$' -and $Matches[1] -ne 'Root\AccioVDD' })
}

Stop-EssaisFiges $null | ForEach-Object { Write-Note $_ }
Remove-RestesEssai $exe $sortieEssais $nom | ForEach-Object { Write-Note $_ }
if (-not (Wait-Condition { (Get-AutresVirtuels).Count -eq 0 } 300)) {
    Write-Note "Annulé : un autre écran virtuel est allumé ($((Get-AutresVirtuels) -join ' ; ')), une session d'un autre logiciel serait coupée."
    return
}
$avant = Get-Disposition
Write-Note "Disposition d'avant : $($avant -join ' | ')"

$debut = Get-Date
$cert = $null
$cer = Join-Path $sortieEssais "$nom.cer"
try {
    Measure-Etape 'Relevé sans pilote' @('ecran-etat') | Out-Null
    $cert = New-SignatureDev $paquet $cer
    Write-Note 'Pilote signé (certificat de développement d''un jour)'
    Measure-Etape 'Installation du pilote' @('essai-ecran', 'installer', (Join-Path $paquet 'AccioVDD.inf')) | Out-Null
    Measure-Etape 'Relevé avec pilote' @('ecran-etat') | Out-Null
    $releve = Get-Content (Join-Path $reglagesEcran 'etat-ecran.json') -Raw | ConvertFrom-Json
    Write-Note "  Matériel relevé : $($releve.materiel -join ' | ')"

    # Miroir : l'écran virtuel affiché, trois façons de demander « dupliquer »
    $r = Invoke-AccioPC $exe @('essai-ecran', 'miroir', '1920', '1080', '60') 120
    Write-Note "Miroir (code $($r.Code)) :"
    foreach ($l in $r.Lignes) { Write-Note "  $l" }
    Measure-Etape 'Masquage après le miroir' @('essai-ecran', 'masquer') | Out-Null
    $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 10
    Write-Note "  Disposition d'avant revenue : $revenue ($((Get-Disposition) -join ' | '))"

    $env:SUNSHINE_CLIENT_NAME = $appareil
    # Définition d'un iPhone (aucun écran du PC ne l'a), puis une définition commune
    # Après une session Même image, Windows reprend sa disposition enregistrée : chaque mode est
    # aussi essayé juste après elle
    foreach ($cas in @('eteint', 2796, 1290, 120), @('cote', 2796, 1290, 120), @('telquel', 2796, 1290, 120),
        @('meme', 2796, 1290, 120), @('meme', 1920, 1080, 60), @('eteint', 2796, 1290, 120),
        @('meme', 2796, 1290, 120), @('cote', 1920, 1080, 60)) {
        if ((Get-AutresVirtuels).Count -gt 0) { throw "Un autre écran virtuel s'est allumé (session d'un autre logiciel) : essai arrêté" }
        $mode = $cas[0]
        $definition = @("$($cas[1])", "$($cas[2])", "$($cas[3])")
        Measure-Etape "Choix « $mode »" @('essai-ecran', 'choix', $appareil, $mode) | Out-Null
        Measure-Etape "  Début de session ($mode, $($definition -join ' '))" (@('session-ecran', 'debut') + $definition) -Tolerer | Out-Null
        $ecarts = @()
        $premiere = Get-Disposition
        for ($i = 0; $i -lt 5; $i++) {
            Start-Sleep -Seconds 1
            if ((Get-AutresVirtuels).Count -gt 0) { throw "Un autre écran virtuel s'est allumé (session d'un autre logiciel) : essai arrêté" }
            $d = Get-Disposition
            if (($d -join ' | ') -ne ($premiere -join ' | ')) { $ecarts += "à $($i + 1) s : $($d -join ' | ')" }
        }
        Write-Note "  Disposition : $($premiere -join ' | ')$(if ($ecarts) { " ; changements : $($ecarts -join ' ; ')" } else { ' (stable 5 s)' })"
        $session = Get-Content (Join-Path $reglagesEcran 'session.json') -Raw | ConvertFrom-Json
        Write-Note "  session.json : active $($session.active), appareil $($session.appareil), mode $($session.mode), définition $($session.definition)"
        Measure-Etape "  Fin de session ($mode)" @('session-ecran', 'fin') -Tolerer | Out-Null
        $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 10
        Write-Note "  Disposition d'avant revenue : $revenue"
    }
    Remove-Item Env:\SUNSHINE_CLIENT_NAME
}
finally {
    Write-Note "Retrait du pilote : $((Invoke-AccioPC $exe @('essai-ecran', 'retirer') 90).Sortie)"
    Remove-SignatureDev $cert $cer | Out-Null
    $final = Get-Disposition
    Write-Note "Disposition finale identique à celle d'avant : $(($final -join ' | ') -eq ($avant -join ' | ')) ($($final -join ' | '))"
    Write-Note "Restes : périphérique $([bool](Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' })), clé $(Test-Path 'HKLM:\SOFTWARE\Accio PC'), dossier $(Test-Path (Join-Path $env:ProgramData 'Accio PC'))"
    $bloques = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $debut; Id = 10110, 10111, 10120 } -ErrorAction SilentlyContinue)
    Write-Note "Hôte du pilote bloqué ou tué (événements 10110, 10111, 10120) : $($bloques.Count)"
    Write-Note 'FIN'
}
