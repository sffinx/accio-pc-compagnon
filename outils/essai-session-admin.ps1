# Essai de vraies sessions avec l'écran du PC éteint (droits d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build ; pilote compilé (voir pilote/ecran-virtuel/LISEZMOI.md) ;
#   dans reseau/pont : go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe ;
#   outils/moteur-essai.ps1 -Preparer ; Moonlight portable (son dossier en paramètre).
#
# Puis, élevé :
#   pwsh -File outils/essai-session-admin.ps1 -Moonlight <dossier de Moonlight portable>
#
# Ce qu'il fait et vérifie :
#   - pilote installé (signature d'un jour) ; moteur d'essai réglé pour lancer
#     « accio-pc session-ecran debut|fin » à chaque session ; service d'essai installé ;
#   - Moonlight appairé au moteur d'essai, puis trois sessions :
#     1. 2796 × 1290 à 120 Hz : l'écran virtuel seul allumé, au bon mode, relevé chaque seconde
#        pendant 30 s (l'écran du PC ne doit pas se rallumer) ; à la fin, la disposition d'avant ;
#     2. 1920 × 1080 à 60 Hz : idem sur 10 s ;
#     3. moteur tué en pleine session : le service retire l'écran virtuel, l'écran du PC revient ;
#   - tout est retiré (service, pilote, certificat, réglage du moteur d'essai), puis les
#     événements de l'hôte du pilote sont relevés.
# L'écran du PC est éteint pendant les sessions (environ 1 min 30 en tout). Si un autre écran
# virtuel est allumé (session d'un autre logiciel), l'essai attend 5 min qu'il s'éteigne, puis
# s'annule plutôt que de la couper.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-session-<date>.txt, journaux à côté.

#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Moonlight
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$pont = Join-Path $depot 'target\debug\accio-pc-reseau.exe'
$paquet = Join-Path $depot 'pilote\ecran-virtuel\x64\Release\AccioVDD'
$moteur = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moteur'
$sunshine = Join-Path $moteur 'sunshine.exe'
$conf = Join-Path $moteur 'config\sunshine.conf'
$journalMoteur = Join-Path $moteur 'config\sunshine.log'
$moonlightExe = Join-Path $Moonlight 'Moonlight.exe'
$journalSession = Join-Path $env:ProgramData 'Accio PC\EcranVirtuel\session.log'
$racineService = Join-Path $env:ProgramData 'AccioPC-essai'
$journalService = Join-Path $racineService 'service.log'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-session-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"
$hote = '127.0.0.1:51989'
. (Join-Path $PSScriptRoot 'commun-essais.ps1')

foreach ($requis in $exe, $pont, (Join-Path $paquet 'AccioVDD.dll'), (Join-Path $paquet 'AccioVDD.inf'), (Join-Path $paquet 'acciovdd.cat'),
    $sunshine, $conf, (Join-Path $moteur 'accio-essai.json'), $moonlightExe, (Join-Path $Moonlight 'portable.dat')) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
function Measure-Etape([string] $etape, [string[]] $arguments) {
    $t = Get-Date
    $r = Invoke-AccioPC $exe $arguments 90
    Write-Note ('{0} : {1} (code {2}, {3:N1} s)' -f $etape, $r.Sortie, $(if ($null -eq $r.Code) { 'aucun' } else { $r.Code }), ((Get-Date) - $t).TotalSeconds)
    if ($r.Code -ne 0) { throw "$etape impossible" }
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
# Écrans virtuels d'autres logiciels, allumés (adaptateur « Root\… » autre que le nôtre)
function Get-AutresVirtuels {
    @(& $exe essai-ecran lister 2>$null | Where-Object { $_ -match '\|\s*(Root\\[^|]+?)\s*\|\s*branché\s*$' -and $Matches[1] -ne 'Root\AccioVDD' })
}
function Get-LignesJournal([string] $chemin) { @(Get-Content $chemin -ErrorAction SilentlyContinue) }
function Wait-Journal([string] $chemin, [int] $deja, [string] $motif, [int] $secondes) {
    $ok = Wait-Condition { @(Get-LignesJournal $chemin | Select-Object -Skip $deja | Select-String $motif).Count -ge 1 } $secondes
    $lignes = @(Get-LignesJournal $chemin | Select-Object -Skip $deja | Select-String $motif | ForEach-Object { $_.Line.Substring([Math]::Min(24, $_.Line.Length)) })
    [pscustomobject]@{ Vu = $ok; Lignes = $lignes }
}
function Get-ProcessusChemin([string] $chemin) {
    @(Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path $chemin -Leaf)'" | Where-Object { $_.ExecutablePath -eq $chemin })
}
function Start-Moonlight([string] $arguments) {
    Start-Process -FilePath $moonlightExe -WorkingDirectory $Moonlight -PassThru -ArgumentList $arguments
}
function Stop-Flux($p) {
    Start-Process -FilePath $moonlightExe -WorkingDirectory $Moonlight -WindowStyle Hidden -Wait -ArgumentList "quit $hote" | Out-Null
    if (-not $p.WaitForExit(15000)) { Stop-Process -Id $p.Id -Force }
}
function Get-CaptureMoteur([int] $deja) {
    @(Get-LignesJournal $journalMoteur | Select-Object -Skip $deja | Select-String 'Desktop resolution \[([^\]]+)\]' | ForEach-Object { $_.Matches[0].Groups[1].Value })
}

# Une session : flux, vérifications pendant `$secondes`, fin, disposition revenue
function Test-Session([string] $etiquette, [int] $largeur, [int] $hauteur, [int] $frequence, [int] $secondes) {
    $dejaSession = (Get-LignesJournal $journalSession).Count
    $dejaMoteur = (Get-LignesJournal $journalMoteur).Count
    $t = Get-Date
    $flux = Start-Moonlight "stream $hote Desktop --resolution ${largeur}x$hauteur --fps $frequence --bitrate 5000 --display-mode windowed --quit-after --audio-on-host"
    $debut = Wait-Journal $journalSession $dejaSession 'Début de session' 45
    Write-Note ('{0} : {1} ({2:N1} s après le lancement de Moonlight)' -f $etiquette, ($(if ($debut.Vu) { $debut.Lignes -join ' ' } else { 'aucun début de session' })), ((Get-Date) - $t).TotalSeconds)
    $attendu = "$largeur × $hauteur à $frequence Hz en (0, 0)"
    $ecarts = 0
    $premierEcart = $null
    for ($i = 0; $i -lt $secondes; $i++) {
        $d = Get-Disposition
        if ($d.Count -ne 1 -or $d[0] -notlike "*$attendu") {
            $ecarts++
            if (-not $premierEcart) { $premierEcart = "à $i s : $($d -join ' | ')" }
        }
        Start-Sleep -Seconds 1
    }
    Write-Note "  Disposition pendant $secondes s : $(if ($ecarts -eq 0) { "écran virtuel seul, $attendu, à chaque relevé" } else { "$ecarts écart(s), premier $premierEcart" })"
    Write-Note "  Capture du moteur : $((Get-CaptureMoteur $dejaMoteur) -join ', ') ; Moonlight encore en flux : $(-not $flux.HasExited)"
    $t = Get-Date
    Stop-Flux $flux
    $fin = Wait-Journal $journalSession $dejaSession 'Fin de session' 30
    $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 10
    Write-Note ('  {0} ({1:N1} s) ; disposition d''avant revenue : {2}' -f ($(if ($fin.Vu) { $fin.Lignes -join ' ' } else { 'aucune fin de session' })), ((Get-Date) - $t).TotalSeconds, $revenue)
}

Remove-RestesEssai $exe $sortieEssais $nom | ForEach-Object { Write-Note $_ }
# Session d'un autre logiciel en cours : on attend qu'elle finisse, sinon on ne touche à rien
if (-not (Wait-Condition { (Get-AutresVirtuels).Count -eq 0 } 300)) {
    Write-Note "Annulé : un autre écran virtuel est allumé ($((Get-AutresVirtuels) -join ' ; ')), une session d'un autre logiciel serait coupée."
    return
}
$avant = Get-Disposition
Write-Note "Disposition d'avant : $($avant -join ' | ')"

$debut = Get-Date
$cert = $null
$cer = Join-Path $sortieEssais "$nom.cer"
$confAvant = $null
try {
    $cert = New-SignatureDev $paquet $cer
    Write-Note 'Pilote signé (certificat de développement d''un jour)'
    Measure-Etape 'Installation du pilote' @('essai-ecran', 'installer', (Join-Path $paquet 'AccioVDD.inf'))

    # Moteur d'essai : nos commandes au début et à la fin de chaque session, sans réglage
    # d'écran de sa part
    $confAvant = [IO.File]::ReadAllText($conf)
    $chemin = $exe.Replace('\', '\\')
    $commandes = 'global_prep_cmd = [{"do":"\"' + $chemin + '\" session-ecran debut","undo":"\"' + $chemin + '\" session-ecran fin","elevated":true}]'
    [IO.File]::WriteAllText($conf, $confAvant.TrimEnd() + "`r`ndd_configuration_option = disabled`r`n$commandes`r`n", [Text.UTF8Encoding]::new($false))
    Measure-Etape 'Service d''essai' @('essai-service', 'installer')
    # Premier démarrage d'un moteur remis à zéro : certificats créés et encodeurs essayés,
    # environ 35 s le 2026-12-02
    $t = Get-Date
    $ecoute = Wait-Condition { [bool](Get-NetTCPConnection -State Listen -LocalPort 51990 -ErrorAction SilentlyContinue) } 90
    Write-Note ('Moteur d''essai en écoute : {0} ({1:N0} s)' -f $ecoute, ((Get-Date) - $t).TotalSeconds)
    if (-not $ecoute) { throw 'Le moteur d''essai n''écoute pas après 90 s' }

    # Appairage de Moonlight, code donné par le compagnon
    $sortieAssoc = Join-Path $sortieEssais "$nom-association.txt"
    $assoc = Start-Process -FilePath $exe -ArgumentList 'essai-association' -WorkingDirectory $depot -WindowStyle Hidden -PassThru -RedirectStandardOutput $sortieAssoc
    Wait-Condition { (Get-LignesJournal $sortieAssoc) -match "Code d'appairage : \d{4}" } 20 | Out-Null
    $code = [regex]::Match(((Get-LignesJournal $sortieAssoc) -join "`n"), "Code d'appairage : (\d{4})").Groups[1].Value
    if (-not $code) { throw 'Code d''appairage absent' }
    $paire = Start-Moonlight "pair $hote --pin $code"
    $fini = $assoc.WaitForExit(60000)
    Write-Note "Appairage de Moonlight : $(if ($fini -and ((Get-LignesJournal $sortieAssoc) -match 'Appairé')) { 'fait' } else { 'échec' })"
    if (-not $paire.HasExited) { $paire.CloseMainWindow() | Out-Null; if (-not $paire.WaitForExit(5000)) { Stop-Process -Id $paire.Id -Force } }

    Test-Session 'Session 1' 2796 1290 120 30
    Test-Session 'Session 2' 1920 1080 60 10

    # Session 3 : le moteur s'arrête en pleine session, sans sa commande de fin
    $dejaSession = (Get-LignesJournal $journalSession).Count
    $dejaService = (Get-LignesJournal $journalService).Count
    $flux = Start-Moonlight "stream $hote Desktop --resolution 2796x1290 --fps 120 --bitrate 5000 --display-mode windowed --quit-after --audio-on-host"
    $vu = (Wait-Journal $journalSession $dejaSession 'Début de session' 45).Vu
    Start-Sleep -Seconds 3
    Write-Note "Session 3 : début vu $vu ; disposition : $((Get-Disposition) -join ' | ')"
    $t = Get-Date
    Get-ProcessusChemin $sunshine | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
    $filet = Wait-Journal $journalService $dejaService 'Écran virtuel retiré' 20
    $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 15
    Write-Note ('  Moteur tué : {0} ; disposition d''avant revenue : {1} ({2:N1} s)' -f ($(if ($filet.Vu) { $filet.Lignes -join ' ' } else { 'aucun retrait par le service' })), $revenue, ((Get-Date) - $t).TotalSeconds)
    if (-not $flux.HasExited) { Stop-Process -Id $flux.Id -Force }
}
finally {
    Get-ProcessusChemin $moonlightExe | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    if (Get-Service AccioPCEssai -ErrorAction SilentlyContinue) {
        Write-Note "Retrait du service : $((Invoke-AccioPC $exe @('essai-service', 'retirer') 90).Sortie)"
    }
    if ($null -ne $confAvant) { [IO.File]::WriteAllText($conf, $confAvant, [Text.UTF8Encoding]::new($false)) }
    foreach ($j in @(@($journalSession, 'session'), @($journalService, 'service'))) {
        if (Test-Path $j[0]) { Copy-Item $j[0] (Join-Path $sortieEssais "$nom-$($j[1]).txt") }
    }
    Write-Note "Retrait du pilote : $((Invoke-AccioPC $exe @('essai-ecran', 'retirer') 90).Sortie)"
    Remove-SignatureDev $cert $cer | Out-Null
    if (Test-Path $racineService) { Remove-Item $racineService -Recurse -Force }
    $final = Get-Disposition
    Write-Note "Disposition finale identique à celle d'avant : $(($final -join ' | ') -eq ($avant -join ' | ')) ($($final -join ' | '))"
    Write-Note "Restes : périphérique $([bool](Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\AccioVDD' })), clé $(Test-Path 'HKLM:\SOFTWARE\Accio PC'), dossier $(Test-Path (Join-Path $env:ProgramData 'Accio PC')), service $([bool](Get-Service AccioPCEssai -ErrorAction SilentlyContinue))"
    $bloques = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $debut; Id = 10110, 10111, 10120 } -ErrorAction SilentlyContinue)
    Write-Note "Hôte du pilote bloqué ou tué (événements 10110, 10111, 10120) : $($bloques.Count)"
    Write-Note 'FIN'
}
