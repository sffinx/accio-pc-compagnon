# Essai de vraies sessions avec l'écran du PC éteint (droits d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build ; pilote compilé (voir pilote/ecran-virtuel/LISEZMOI.md) ;
#   dans reseau/pont : go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe ;
#   pwsh -File outils/construire-moteur.ps1 (moteur dans target\engine) ;
#   Moonlight portable (client d'essai, son dossier en paramètre).
#
# Puis, élevé :
#   pwsh -File outils/essai-session-admin.ps1 -Moonlight <dossier de Moonlight portable>
#
# Ce qu'il fait et vérifie :
#   - pilote installé (signature d'un jour) ; service d'essai installé : il écrit la config du
#     moteur (« accio-pc session-ecran debut|fin » à chaque session) et le lance ;
#   - rien de visible au nom de Sunshine ou de Moonlight : Gestionnaire des tâches (onglets
#     Processus et Détails, avec captures), fenêtres et icônes de notification du moteur ;
#   - Moonlight appairé par le canal (code donné par le compagnon), puis des sessions de l'appli
#     « Bureau » :
#     1. 2796 × 1290 à 120 Hz : l'écran virtuel seul allumé, au bon mode, relevé chaque seconde
#        pendant 30 s (l'écran du PC ne doit pas se rallumer) ; à la fin, la disposition d'avant ;
#     2. 1920 × 1080 à 60 Hz : idem sur 10 s ;
#     modes choisis pour l'appareil (`essai-ecran choix`), 10 s chacun : Côte à côte (écran
#     virtuel principal, écran du PC à droite), Même image (une seule source pour les deux),
#     Tel quel (aucun écran virtuel), puis Éteint ; à chaque fois, ce que le moteur capture et
#     l'état de la session vu par le canal de l'interface ;
#     3. moteur tué en pleine session : le service retire l'écran virtuel, l'écran du PC revient ;
#   - tout est retiré (service, pilote, certificat, état du service d'essai), puis les
#     événements de l'hôte du pilote sont relevés.
# L'écran du PC change pendant les sessions (environ 2 min 30 en tout). Si un autre écran
# virtuel est allumé (session d'un autre logiciel), l'essai attend 5 min qu'il s'éteigne, puis
# s'annule plutôt que de la couper ; s'il s'allume pendant l'essai, l'essai s'arrête et range.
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
$moteurExe = Join-Path $depot 'target\engine\accio-pc-moteur.exe'
# Copie neuve de Moonlight portable, sans configuration ni identité, refaite à chaque essai et
# supprimée à la fin : l'original n'est jamais touché, et aucun hôte d'un essai précédent ne s'y
# mêle (le 2026-12-02, un ancien « Accio PC (essai) » gardé par l'original bloquait l'appairage)
$moonlightEssai = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\moonlight'
$moonlightExe = Join-Path $moonlightEssai 'Moonlight.exe'
$journalSession = Join-Path $env:ProgramData 'Accio PC\EcranVirtuel\session.log'
$racineService = Join-Path $env:ProgramData 'AccioPC-essai'
$journalService = Join-Path $racineService 'service.log'
$journalMoteur = Join-Path $racineService 'Moteur\moteur.log'
$sortieMoteur = Join-Path $racineService 'moteur-sortie.log'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-session-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
$rapport = Join-Path $sortieEssais "$nom.txt"
. (Join-Path $PSScriptRoot 'commun-essais.ps1')

foreach ($requis in $exe, $pont, (Join-Path $paquet 'AccioVDD.dll'), (Join-Path $paquet 'AccioVDD.inf'), (Join-Path $paquet 'acciovdd.cat'),
    $moteurExe, (Join-Path $Moonlight 'Moonlight.exe'), (Join-Path $Moonlight 'portable.dat')) {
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
function Start-Moonlight([string] $arguments, [string] $etape) {
    # Journal de Moonlight gardé à côté du rapport : sans lui, un flux qui ne démarre pas ne dit rien
    Start-Process -FilePath $moonlightExe -WorkingDirectory $moonlightEssai -PassThru -ArgumentList $arguments `
        -RedirectStandardOutput (Join-Path $sortieEssais "$nom-moonlight-$etape.txt") `
        -RedirectStandardError (Join-Path $sortieEssais "$nom-moonlight-$etape-erreurs.txt")
}
# Résumé du journal de Moonlight : erreurs et étapes du flux
function Get-ResumeMoonlight([string] $etape) {
    $lignes = @(Get-LignesJournal (Join-Path $sortieEssais "$nom-moonlight-$etape.txt")) + @(Get-LignesJournal (Join-Path $sortieEssais "$nom-moonlight-$etape-erreurs.txt"))
    $utiles = @($lignes | Select-String -Pattern 'Error|error|failed|Failed|Critical|Starting RTSP|Received first video|Launch response|status_code' -CaseSensitive | Select-Object -First 4 | ForEach-Object { $_.Line.Trim() })
    "$($lignes.Count) lignes$(if ($utiles) { ' ; ' + ($utiles -join ' | ') })"
}
# Fin du flux comme un appareil qui quitte : l'appli est fermée par l'interface du moteur (la
# commande de fin de session s'exécute), puis Moonlight s'arrête de lui-même. « Moonlight quit »
# n'est pas utilisé : le 2026-12-02, il est resté sans fin sans fenêtre visible.
function Stop-Flux($p) {
    $r = Invoke-AccioPC $exe @('essai-moteur', 'fermer-appli', '--service') 20
    if (-not $p.WaitForExit(15000)) { Stop-Process -Id $p.Id -Force }
    $r.Sortie
}
function Get-CaptureMoteur([int] $deja) {
    @(Get-LignesJournal $journalMoteur | Select-Object -Skip $deja | Select-String 'Desktop resolution \[([^\]]+)\]' | ForEach-Object { $_.Matches[0].Groups[1].Value })
}

# Une session : flux, vérifications pendant `$secondes`, fin, disposition revenue
# Disposition attendue pendant une session, selon le mode
function Test-Disposition([string[]] $d, [string] $mode, [int] $largeur, [int] $hauteur, [int] $frequence) {
    $virtuel = "$largeur × $hauteur à $frequence Hz en (0, 0)"
    switch ($mode) {
        'eteint' { $d.Count -eq 1 -and $d[0] -like "*$virtuel" }
        'cote' { $d.Count -eq 2 -and @($d | Where-Object { $_ -like "*$virtuel" }).Count -eq 1 -and @($d | Where-Object { $_ -like "*$script:definitionPc à * Hz en ($largeur, 0)" }).Count -eq 1 }
        'meme' { $d.Count -eq 2 -and @($d | Where-Object { $_ -like "* $largeur × $hauteur à * Hz en (0, 0)" }).Count -eq 2 -and @($d | ForEach-Object { ($_ -split ' ')[0] } | Select-Object -Unique).Count -eq 1 }
        'telquel' { ($d -join ' | ') -eq ($avant -join ' | ') }
    }
}

function Test-Session([string] $etiquette, [int] $largeur, [int] $hauteur, [int] $frequence, [int] $secondes, [string] $mode = 'eteint') {
    $choix = Invoke-AccioPC $exe @('essai-ecran', 'choix', $appareil, $mode) 20
    if ($choix.Code -ne 0) { throw "Choix du mode $mode impossible : $($choix.Sortie)" }
    $dejaSession = (Get-LignesJournal $journalSession).Count
    $dejaMoteur = (Get-LignesJournal $journalMoteur).Count
    $t = Get-Date
    $etape = $etiquette.Replace(' ', '').ToLower()
    $flux = Start-Moonlight "stream $hote Bureau --resolution ${largeur}x$hauteur --fps $frequence --bitrate 5000 --display-mode windowed --quit-after --audio-on-host" $etape
    $debut = Wait-Journal $journalSession $dejaSession 'Début de session' 45
    Write-Note ('{0} : {1} ({2:N1} s après le lancement de Moonlight)' -f $etiquette, ($(if ($debut.Vu) { $debut.Lignes -join ' ' } else { 'aucun début de session' })), ((Get-Date) - $t).TotalSeconds)
    if (-not $debut.Vu) {
        Write-Note "  Moonlight : $(Get-ResumeMoonlight $etape)"
        if (-not $flux.HasExited) { Stop-Process -Id $flux.Id -Force }
        throw "$etiquette : la session n'a pas commencé"
    }
    $ecarts = 0
    $premierEcart = $null
    # Sorties d'écran vues par DirectX, comme le moteur les voit pour capturer
    $materiel = Invoke-AccioPC $exe @('materiel', '--json') 20
    $sorties = try { ($materiel.Sortie | ConvertFrom-Json).ecrans | ForEach-Object { '{0} {1} × {2} à {3} Hz (carte {4})' -f $_.nom_systeme, $_.largeur, $_.hauteur, $_.frequence_hz, $_.carte } } catch { "illisibles : $($materiel.Sortie)" }
    Write-Note "  Sorties DirectX branchées : $($sorties -join ' | ')"
    $premiere = @(Get-Disposition)
    for ($i = 0; $i -lt $secondes; $i++) {
        if ((Get-AutresVirtuels).Count -gt 0) { throw "Un autre écran virtuel s'est allumé (session d'un autre logiciel) : essai arrêté" }
        # @() : une fonction qui rend une seule ligne la rend en texte, et [0] lirait son premier caractère
        $d = @(Get-Disposition)
        if (-not (Test-Disposition $d $mode $largeur $hauteur $frequence)) {
            $ecarts++
            if (-not $premierEcart) { $premierEcart = "à $i s : $($d -join ' | ')" }
        }
        Start-Sleep -Seconds 1
    }
    Write-Note "  Disposition (mode $mode) : $($premiere -join ' | ') ; pendant $secondes s : $(if ($ecarts -eq 0) { 'conforme à chaque relevé' } else { "$ecarts écart(s), premier $premierEcart" })"
    $etat = (Invoke-AccioPC $exe @('essai-canal', 'etat') 20).Lignes | ForEach-Object { try { $_ | ConvertFrom-Json -Depth 20 } catch { } } | Where-Object { $_.id -eq 1 } | Select-Object -First 1
    Write-Note "  Canal : moteur $($etat.donnees.moteur.etat), session active $($etat.donnees.session.active), appareil « $($etat.donnees.session.appareil) », $($etat.donnees.session.definition)"
    $captureAttendue = if ($mode -eq 'telquel') { $script:definitionPc -replace ' × ', 'x' } else { "${largeur}x$hauteur" }
    $captures = @(Get-CaptureMoteur $dejaMoteur)
    Write-Note "  Capture du moteur : $($captures -join ', ') (attendue $captureAttendue : $(@($captures | Select-Object -Last 1) -eq $captureAttendue)) ; Moonlight encore en flux : $(-not $flux.HasExited)"
    $t = Get-Date
    $arret = Stop-Flux $flux
    $fin = Wait-Journal $journalSession $dejaSession 'Fin de session' 30
    $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 10
    Write-Note ('  {0} : {1} ({2:N1} s) ; disposition d''avant revenue : {3}' -f $arret, ($(if ($fin.Vu) { $fin.Lignes -join ' ' } else { 'aucune fin de session' })), ((Get-Date) - $t).TotalSeconds, $revenue)
    Write-Note "  Moonlight : $(Get-ResumeMoonlight $etape)"
}

Stop-EssaisFiges $Moonlight | ForEach-Object { Write-Note $_ }
Stop-EssaisFiges $moonlightEssai | ForEach-Object { Write-Note $_ }
if (Test-Path $moonlightEssai) { Remove-Item $moonlightEssai -Recurse -Force }
New-Item -ItemType Directory $moonlightEssai | Out-Null
Get-ChildItem $Moonlight | Where-Object { $_.Name -notin 'Moonlight Game Streaming Project', 'cache' -and $_.Name -notlike 'Moonlight-*.log' } |
    Copy-Item -Destination $moonlightEssai -Recurse
Remove-RestesEssai $exe $sortieEssais $nom | ForEach-Object { Write-Note $_ }
if (Test-Path $racineService) { Remove-Item $racineService -Recurse -Force }
$iconesAvant = Get-IconesNotification
# Session d'un autre logiciel en cours : on attend qu'elle finisse, sinon on ne touche à rien
if (-not (Wait-Condition { (Get-AutresVirtuels).Count -eq 0 } 300)) {
    Write-Note "Annulé : un autre écran virtuel est allumé ($((Get-AutresVirtuels) -join ' ; ')), une session d'un autre logiciel serait coupée."
    return
}
$avant = Get-Disposition
Write-Note "Disposition d'avant : $($avant -join ' | ')"
# Définition de l'écran du PC principal (« 2560 × 1440 »), pour Côte à côte et Tel quel
$script:definitionPc = [regex]::Match(($avant | Where-Object { $_ -like '* en (0, 0)' } | Select-Object -First 1), '(\d+ × \d+)').Groups[1].Value
$debut = Get-Date
$cert = $null
$cer = Join-Path $sortieEssais "$nom.cer"
try {
    $cert = New-SignatureDev $paquet $cer
    Write-Note 'Pilote signé (certificat de développement d''un jour)'
    Measure-Etape 'Installation du pilote' @('essai-ecran', 'installer', (Join-Path $paquet 'AccioVDD.inf'))
    Measure-Etape 'Service d''essai' @('essai-service', 'installer')
    # Plage de ports choisie par le service d'essai
    $base = (Get-Content (Join-Path $racineService 'ports.json') -Raw | ConvertFrom-Json).base
    $hote = "127.0.0.1:$base"
    # Premier démarrage d'un moteur remis à zéro : certificat créé et encodeurs essayés
    $t = Get-Date
    $pret = Wait-Condition { (Get-Etat).moteur.etat -eq 'pret' } 90
    Write-Note ('Moteur prêt (canal) : {0} ({1:N0} s) ; base {2}' -f $pret, ((Get-Date) - $t).TotalSeconds, $base)
    if (-not $pret) { throw 'Le moteur n''est pas prêt après 90 s' }
    Write-Note "Configuration : $(@(Get-LignesJournal $journalService | Select-String 'Moteur configuré' | ForEach-Object { $_.Line.Substring(24) }) -join ' | ')"

    # Ce que l'utilisateur voit du moteur au repos
    $processusMoteur = @(Get-ProcessusChemin $moteurExe)[0]
    Get-GestionnaireTaches $processusMoteur.ProcessId @{ 'Processus' = 'Accio PC - diffusion'; 'Détails' = 'accio-pc-moteur.exe' } (Join-Path $sortieEssais "$nom-gestionnaire") | ForEach-Object { Write-Note $_ }
    Get-TracesMoteur $moteurExe $journalMoteur $sortieMoteur $iconesAvant | ForEach-Object { Write-Note $_ }

    # Appairage de Moonlight par le canal, code donné par le compagnon (service d'essai). Un
    # second essai si Moonlight ne termine pas (sur ce PC, il trouve aussi par mDNS les autres
    # logiciels de streaming et peut changer d'adresse en cours de route)
    $appaire = $false
    for ($tentative = 1; $tentative -le 2 -and -not $appaire; $tentative++) {
        $code = (Invoke-Canal 'association.demarrer').Reponse.donnees.essai_code
        if (-not $code) { throw 'Code d''appairage absent' }
        $paire = Start-Moonlight "pair $hote --pin $code" "appairage$tentative"
        $appaire = Wait-Condition { (Get-Etat).association.etat -eq 'appaire' } 60
        if (-not $paire.WaitForExit(5000)) { Stop-Process -Id $paire.Id -Force; $paire.WaitForExit(5000) | Out-Null }
        Write-Note "Appairage de Moonlight, essai $tentative : $(if ($appaire) { 'fait' } else { "non abouti ($(Get-ResumeMoonlight "appairage$tentative"))" })"
    }
    if (-not $appaire) { throw 'Appairage de Moonlight impossible' }
    # Nom de l'appareil dans le moteur, donné à chaque session (`ACCIO_CLIENT_NAME`) : son mode
    # d'écran est gardé sous ce nom
    $appareil = (Get-Etat).association.appareil
    Write-Note "Appareil appairé : « $appareil »"

    Test-Session 'Session 1' 2796 1290 120 30
    Test-Session 'Session 2' 1920 1080 60 10
    Test-Session 'Côte à côte' 2796 1290 120 10 'cote'
    Test-Session 'Même image' 2796 1290 120 10 'meme'
    Test-Session 'Tel quel' 1920 1080 60 10 'telquel'
    Test-Session 'Même image, 2e' 1920 1080 60 10 'meme'
    Test-Session 'Même image, 3e' 2796 1290 120 10 'meme'
    Test-Session 'Éteint après les autres modes' 2796 1290 120 10 'eteint'
    # Après les sessions : fenêtres, icônes de notification et journal du moteur
    Write-Note 'Après les sessions :'
    Get-TracesMoteur $moteurExe $journalMoteur $sortieMoteur $iconesAvant | ForEach-Object { Write-Note "  $_" }
    $sautes = @(Get-LignesJournal $journalMoteur | Select-String 'Encoder reenumeration skipped').Count
    Write-Note "  Test des encodeurs gardé (sessions sans nouveau test) : $sautes"

    # Session 3 : le moteur s'arrête en pleine session, sans sa commande de fin
    $dejaSession = (Get-LignesJournal $journalSession).Count
    $dejaService = (Get-LignesJournal $journalService).Count
    $flux = Start-Moonlight "stream $hote Bureau --resolution 2796x1290 --fps 120 --bitrate 5000 --display-mode windowed --quit-after --audio-on-host" 'session3'
    $vu = (Wait-Journal $journalSession $dejaSession 'Début de session' 45).Vu
    Start-Sleep -Seconds 3
    Write-Note "Session 3 : début vu $vu ; disposition : $((Get-Disposition) -join ' | ')"
    $t = Get-Date
    Get-ProcessusChemin $moteurExe | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
    $filet = Wait-Journal $journalService $dejaService 'Écran virtuel retiré' 20
    $revenue = Wait-Condition { ((Get-Disposition) -join ' | ') -eq ($avant -join ' | ') } 15
    Write-Note ('  Moteur tué : {0} ; disposition d''avant revenue : {1} ({2:N1} s)' -f ($(if ($filet.Vu) { $filet.Lignes -join ' ' } else { 'aucun retrait par le service' })), $revenue, ((Get-Date) - $t).TotalSeconds)
    if (-not $flux.HasExited) { Stop-Process -Id $flux.Id -Force }
}
finally {
    Get-ProcessusChemin $moonlightExe | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    if (Test-Path $moonlightEssai) { Remove-Item $moonlightEssai -Recurse -Force -ErrorAction SilentlyContinue }
    if (Get-Service AccioPCEssai -ErrorAction SilentlyContinue) {
        Write-Note "Retrait du service : $((Invoke-AccioPC $exe @('essai-service', 'retirer') 90).Sortie)"
    }
    foreach ($j in @(@($journalMoteur, 'moteur'), @($sortieMoteur, 'moteur-sortie'))) {
        if (Test-Path $j[0]) { Copy-Item $j[0] (Join-Path $sortieEssais "$nom-$($j[1]).txt") }
    }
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
