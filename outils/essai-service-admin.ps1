# Essai du service du compagnon avec le moteur embarqué et le pont réseau (droits
# d'administrateur, une seule UAC).
#
# Avant, sans droits d'administrateur :
#   cargo build
#   pwsh -File outils/construire-moteur.ps1 (moteur dans target\engine)
#   dans reseau/pont : go build -tags ts_omit_logtail -o ..\..\target\debug\accio-pc-reseau.exe
#
# Puis, élevé :
#   pwsh -File outils/essai-service-admin.ps1
#
# Ce qu'il vérifie :
#   - service installé : moteur (accio-pc-moteur.exe) et pont réseau lancés sous le compte
#     système ; plage de ports choisie et gardée ;
#   - config du moteur écrite par le service : dossier réservé au système et aux
#     administrateurs, identifiants chiffrés (DPAPI), réglages attendus ; interface du moteur
#     joignable avec ces identifiants ;
#   - rien de visible au nom du moteur d'origine (Get-TracesMoteur) ; ProgramData\Sunshine
#     jamais créé ni modifié ;
#   - dossier d'état du pont : propriétaire Administrateurs, droits protégés, système et
#     administrateurs seulement ; état du pont dans le journal ; pont tué : relancé ;
#   - service retiré : moteur et pont arrêtés, service supprimé ;
#   - journal du service sans lien, adresse du réseau, compte ni mot de passe.
# Sans compte, le pont contacte le serveur de Tailscale pour préparer un lien de connexion et
# reste « connexion requise ». Tout l'état de l'essai est supprimé à la fin.
# Rapport : %LOCALAPPDATA%\AccioPC-dev\essais\essai-service-<date>.txt, journaux à côté.

#Requires -RunAsAdministrator
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$depot = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $depot 'target\debug\accio-pc.exe'
$pont = Join-Path $depot 'target\debug\accio-pc-reseau.exe'
$moteurExe = Join-Path $depot 'target\engine\accio-pc-moteur.exe'
$racine = Join-Path $env:ProgramData 'AccioPC-essai'
$dossierMoteur = Join-Path $racine 'Moteur'
$etatPont = Join-Path $racine 'reseau'
$journalService = Join-Path $racine 'service.log'
$sortieMoteur = Join-Path $racine 'moteur-sortie.log'
$undoSunshine = Join-Path $env:ProgramData 'Sunshine'
$sortieEssais = Join-Path $env:LOCALAPPDATA 'AccioPC-dev\essais'
$nom = 'essai-service-{0:yyyy-MM-dd-HHmmss}' -f (Get-Date)
. (Join-Path $PSScriptRoot 'commun-essais.ps1')
$rapport = Join-Path $sortieEssais "$nom.txt"

foreach ($requis in $exe, $pont, $moteurExe) {
    if (-not (Test-Path $requis)) { throw "Absent : $requis (voir l'en-tête de ce script)" }
}
New-Item -ItemType Directory -Force $sortieEssais | Out-Null
Set-Content -Path $rapport -Value '' -Encoding utf8
function Write-Note([string] $texte) {
    $ligne = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $texte
    Add-Content -Path $rapport -Value $ligne -Encoding utf8
    Write-Output $ligne
}
# Processus lancés depuis ce chemin exact
function Get-Processus([string] $chemin) {
    @(Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path $chemin -Leaf)'" | Where-Object { $_.ExecutablePath -eq $chemin })
}
function Wait-Condition([scriptblock] $condition, [int] $secondes) {
    $fin = (Get-Date).AddSeconds($secondes)
    while ((Get-Date) -lt $fin) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    [bool](& $condition)
}
function Get-Sid([string] $compte) {
    ([Security.Principal.NTAccount] $compte).Translate([Security.Principal.SecurityIdentifier]).Value
}
function Write-Droits([string] $etiquette, [string] $chemin) {
    $acl = Get-Acl $chemin
    $regles = $acl.Access | ForEach-Object { '{0} {1}' -f $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value, $_.FileSystemRights }
    Write-Note "$etiquette : propriétaire $(Get-Sid $acl.Owner), protégé $($acl.AreAccessRulesProtected), droits : $($regles -join ' ; ')"
}
function Get-EtatSunshine { if (Test-Path $undoSunshine) { (Get-ChildItem $undoSunshine -Recurse | ForEach-Object { "$($_.Name) $($_.LastWriteTime.ToString('s'))" }) -join ', ' } else { 'absent' } }

Remove-RestesEssai $exe $sortieEssais $nom | ForEach-Object { Write-Note $_ }
if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }
$iconesAvant = Get-IconesNotification
$sunshineAvant = Get-EtatSunshine
Write-Note "ProgramData\Sunshine (autre Sunshine du PC) avant : $sunshineAvant"

try {
    $t = Get-Date
    $r = Invoke-AccioPC $exe @('essai-service', 'installer') 90
    Write-Note ('Installation : {0} (code {1}, {2:N1} s)' -f $r.Sortie, $r.Code, ((Get-Date) - $t).TotalSeconds)
    if ($r.Code -ne 0) { throw 'Installation du service impossible' }
    $base = (Get-Content (Join-Path $racine 'ports.json') -Raw | ConvertFrom-Json).base

    $lances = Wait-Condition { (Get-Processus $moteurExe).Count -ge 1 -and (Get-Processus $pont).Count -ge 1 } 30
    Write-Note ('Moteur et pont lancés : {0} ({1:N1} s après l''installation)' -f $lances, ((Get-Date) - $t).TotalSeconds)
    foreach ($chemin in $moteurExe, $pont) {
        foreach ($p in Get-Processus $chemin) {
            $sid = (Invoke-CimMethod -InputObject $p -MethodName GetOwnerSid).Sid
            Write-Note "  $(Split-Path $chemin -Leaf) : compte $sid, session $($p.SessionId), ligne de commande : $($p.CommandLine)"
        }
    }
    # Premier démarrage : certificat créé, encodeurs essayés
    $ecoute = Wait-Condition { [bool](Get-NetTCPConnection -State Listen -LocalPort ($base + 1) -ErrorAction SilentlyContinue) } 90
    Write-Note ('Interface du moteur en écoute sur base + 1 : {0} ({1:N0} s après l''installation)' -f $ecoute, ((Get-Date) - $t).TotalSeconds)
    $ouverts = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -in (Get-Processus $moteurExe).ProcessId } |
        ForEach-Object { "$($_.LocalAddress):$($_.LocalPort)" } | Sort-Object -Unique)
    Write-Note "  Ports TCP du moteur : $($ouverts -join ', ')"

    Write-Note "Configuration : $(@(Get-Content $journalService | Select-String 'Moteur configuré' | ForEach-Object { $_.Line.Substring(24) }) -join ' | ')"
    Write-Droits 'Dossier d''essai' $racine
    Write-Droits 'Dossier du moteur' $dossierMoteur
    Write-Note "  Fichiers : $((Get-ChildItem $dossierMoteur -Name) -join ', ')"
    $identifiants = Join-Path $dossierMoteur 'identifiants.dpapi'
    $brut = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($identifiants))
    Write-Note "Identifiants chiffrés : $([IO.File]::ReadAllBytes($identifiants).Length) octets, en clair : $($brut -match 'mot_de_passe|utilisateur')"
    $conf = @(Get-Content (Join-Path $dossierMoteur 'moteur.conf'))
    $cles = 'port', 'origin_web_ui_allowed', 'lan_encryption_mode', 'wan_encryption_mode', 'upnp', 'address_family', 'system_tray', 'dd_configuration_option', 'encoder', 'adapter_name'
    Write-Note "Config : $(($conf | Where-Object { $_ -match "^($($cles -join '|')) = " }) -join ' ; ')"
    Write-Note "  Port attendu ($base) : $([bool]($conf -contains "port = $base"))"
    $api = Invoke-AccioPC $exe @('essai-moteur', 'fermer-appli', '--service') 30
    Write-Note "Interface du moteur avec les identifiants chiffrés : $($api.Sortie) (code $($api.Code))"

    Get-TracesMoteur $moteurExe (Join-Path $dossierMoteur 'moteur.log') $sortieMoteur $iconesAvant | ForEach-Object { Write-Note $_ }

    Write-Droits 'Dossier d''état du pont' $etatPont
    $publie = Wait-Condition { [bool](Get-Content $journalService -ErrorAction SilentlyContinue | Select-String 'Accès partout : ') } 30
    $dernier = Get-Content $journalService | Select-String 'Accès partout : ' | Select-Object -Last 1
    Write-Note "État du pont dans le journal : $publie ($(if ($dernier) { $dernier.Line.Substring(24) } else { 'aucun' }))"

    # Pont tué : le service doit le relancer
    $avant = @(Get-Processus $pont | ForEach-Object ProcessId)
    $t = Get-Date
    $avant | ForEach-Object { Stop-Process -Id $_ -Force }
    $relance = Wait-Condition { @(Get-Processus $pont | Where-Object { $_.ProcessId -notin $avant }).Count -ge 1 } 20
    Write-Note ('Pont tué puis relancé : {0} ({1:N1} s)' -f $relance, ((Get-Date) - $t).TotalSeconds)
    $republie = Wait-Condition { @(Get-Content $journalService | Select-String 'Accès partout : ').Count -ge 2 } 30
    Write-Note "État republié après la relance : $republie"
}
finally {
    $t = Get-Date
    $r = Invoke-AccioPC $exe @('essai-service', 'retirer') 90
    Write-Note ('Retrait : {0} (code {1}, {2:N1} s)' -f $r.Sortie, $r.Code, ((Get-Date) - $t).TotalSeconds)
    $arretes = Wait-Condition { (Get-Processus $moteurExe).Count -eq 0 -and (Get-Processus $pont).Count -eq 0 } 30
    Write-Note "Moteur et pont arrêtés : $arretes ; service encore présent : $([bool](Get-Service AccioPCEssai -ErrorAction SilentlyContinue))"
    foreach ($j in @(@($journalService, 'service'), @($sortieMoteur, 'moteur-sortie'), @((Join-Path $dossierMoteur 'moteur.log'), 'moteur'))) {
        if (Test-Path $j[0]) { Copy-Item $j[0] (Join-Path $sortieEssais "$nom-$($j[1]).txt") }
    }
    if (Test-Path $journalService) {
        $journal = @(Get-Content $journalService)
        $fuites = @($journal | Select-String -Pattern 'http', '100\.\d+\.\d+', 'fd7a:', '@', 'mot_de_passe')
        Write-Note "Journal du service : $($journal.Count) lignes ; lien, adresse, compte ou mot de passe : $($fuites.Count)"
    }
    Write-Note "ProgramData\Sunshine après : $(Get-EtatSunshine) (inchangé : $((Get-EtatSunshine) -eq $sunshineAvant))"
    if (Test-Path $racine) { Remove-Item $racine -Recurse -Force }
    Write-Note "Dossier d'essai supprimé : $(-not (Test-Path $racine))"
    Write-Note 'FIN'
}
